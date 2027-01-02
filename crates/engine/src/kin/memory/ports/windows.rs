//! A single local CIM request. Never read a system-wide connection table,
//! remote endpoints or addresses. No sockets are opened for discovery.
use client::job::{Monitor, Observed};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::System::{
    Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
        RPC_C_IMP_LEVEL_IMPERSONATE,
    },
    Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
    Variant::VARIANT,
    Wmi::{
        IWbemLocator, WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY,
        WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_S_FALSE, WBEM_S_NO_ERROR, WbemLocator,
    },
};
use windows::core::{BSTR, w};

const LIMIT: usize = 64;
const WAIT: Duration = Duration::from_secs(3);

pub(crate) struct Snapshot {
    owner: Monitor,
    commands: BTreeMap<u32, Observed>,
    ports: BTreeSet<(u32, u16)>,
    partial: bool,
}

impl Snapshot {
    pub fn finish(self, monitor: &Monitor) -> Option<(Vec<u16>, bool)> {
        if !self.owner.same(monitor) {
            return None;
        }
        let mut found = BTreeSet::new();
        for (pid, port) in self.ports {
            // The very same kernel object must still be in the job. A
            // process that ended while the provider was busy is skipped.
            if self.commands.get(&pid)?.pid(monitor) == Some(pid) {
                found.insert(port);
            }
        }
        Some((found.into_iter().collect(), self.partial))
    }
}

/// A disabled or stalled provider must not block the window or any engine
/// request. Keep at most one outstanding COM worker, even after timeout.
static BUSY: AtomicBool = AtomicBool::new(false);
struct Busy;
impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

pub(crate) fn read(monitor: &Monitor) -> Option<Snapshot> {
    if BUSY.swap(true, Ordering::AcqRel) {
        return None;
    }
    let busy = Busy;
    let (send, receive) = mpsc::sync_channel(1);
    let owner = monitor.clone();
    let deadline = Instant::now() + WAIT;
    std::thread::Builder::new()
        .name("local CIM".into())
        .spawn(move || {
            let _busy = busy;
            let _ = send.send(query(owner, deadline));
        })
        .ok()?;
    receive.recv_timeout(WAIT).ok()?
}

struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: this guard is created on a dedicated thread only after
        // successful initialization. All proxies are already out of scope.
        unsafe { CoUninitialize() };
    }
}

fn query(owner: Monitor, deadline: Instant) -> Option<Snapshot> {
    let list = owner.commands()?;
    let partial = list.len() > LIMIT;
    let mut snapshot = Snapshot {
        owner,
        commands: BTreeMap::new(),
        ports: BTreeSet::new(),
        partial,
    };
    if list.is_empty() {
        return Some(snapshot);
    }
    // SAFETY: thread-local COM initialization and a local-only proxy. No
    // change to process-wide COM security or elevation of the user's token.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()? };
    let _com = Com;
    let services = unsafe {
        let locator: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let none = BSTR::new();
        let local = locator
            .ConnectServer(
                &BSTR::from("ROOT\\StandardCimv2"),
                &none,
                &none,
                &none,
                WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                &none,
                None,
            )
            .ok()?;
        CoSetProxyBlanket(
            &local,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .ok()?;
        local
    };

    for command in list.into_iter().take(LIMIT) {
        if let Some(pid) = command.pid(&snapshot.owner) {
            snapshot.commands.insert(pid, command);
        }
    }
    if snapshot.commands.is_empty() || Instant::now() >= deadline {
        return None;
    }
    let where_clause = snapshot
        .commands
        .keys()
        .map(|pid| format!("OwningProcess={pid}"))
        .collect::<Vec<_>>()
        .join(" OR ");
    // State 2 is LISTEN. Only numeric job members can enter this predicate.
    let query = format!(
        "SELECT OwningProcess, LocalPort FROM MSFT_NetTCPConnection \
         WHERE State=2 AND ({where_clause}) AND \
         (LocalAddress='0.0.0.0' OR LocalAddress='::' OR LocalAddress='::1' \
         OR LocalAddress LIKE '127.%' OR LocalAddress LIKE '::ffff:127.%')"
    );
    // SAFETY: all COM calls stay on this thread. The enumerator receives
    // one initialized slot and returns at most one owned object at a time.
    unsafe {
        let rows = services
            .ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(query.as_str()),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
            .ok()?;
        loop {
            let left = deadline.checked_duration_since(Instant::now())?.as_millis() as i32;
            let mut item = [None];
            let mut count = 0;
            let status = rows.Next(left, &mut item, &mut count);
            if status.0 == WBEM_S_FALSE.0 && count == 0 {
                break;
            }
            if status.0 != WBEM_S_NO_ERROR.0 || count != 1 {
                return None;
            }
            if snapshot.ports.len() == LIMIT {
                snapshot.partial = true;
                break;
            }
            let row = item[0].take()?;
            let mut value = VARIANT::default();
            row.Get(w!("OwningProcess"), 0, &mut value, None, None)
                .ok()?;
            let pid = u32::try_from(&value).ok()?;
            if snapshot.commands.get(&pid)?.pid(&snapshot.owner) == Some(pid) {
                let mut value = VARIANT::default();
                row.Get(w!("LocalPort"), 0, &mut value, None, None).ok()?;
                let port = u16::try_from(&value).ok()?;
                if port != 0 {
                    snapshot.ports.insert((pid, port));
                }
            }
        }
    }
    Some(snapshot)
}
