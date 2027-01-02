//! An incomplete transfer belongs to exactly one authenticated connection.
//! The caller supplies bytes and a display name, never a path for the host.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;

pub(super) const PART: usize = 1024 * 1024;
pub(super) const MAX: usize = 25 * PART;

#[derive(Default)]
pub(super) struct Upload(Option<Transfer>);
struct Transfer {
    chat: String,
    token: String,
    name: String,
    size: usize,
    bytes: Vec<u8>,
    expires: std::time::Instant,
}
fn decode(data: &Value, limit: usize) -> Result<Vec<u8>> {
    let s = data.as_str().context("missing part")?;
    ensure!(
        !s.is_empty() && s.len() <= limit.div_ceil(3) * 4,
        "bad length"
    );
    let bytes = B64.decode(s)?;
    ensure!(!bytes.is_empty() && bytes.len() <= limit, "bad size");
    Ok(bytes)
}
fn name(value: &Value) -> Result<String> {
    let s = value
        .as_str()
        .filter(|s| s.len() <= 2048 && s.chars().count() <= 512)
        .context("missing name")?;
    let s: String = s
        .chars()
        .skip(s.chars().count().saturating_sub(60))
        .map(|c| {
            if c.is_alphanumeric() || "._ -".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim_end_matches(['.', ' ']);
    ensure!(!s.is_empty(), "empty name");
    Ok(s.into())
}
impl Upload {
    pub fn expire(&mut self) {
        if self
            .0
            .as_ref()
            .is_some_and(|p| p.expires <= std::time::Instant::now())
        {
            self.0 = None;
        }
    }
    pub fn part(&mut self, chat: &str, m: &Value) -> Result<usize> {
        self.expire();
        let size = m["size"]
            .as_u64()
            .filter(|&n| n > 0 && n <= MAX as u64)
            .context("bad size")? as usize;
        let offset = m["offset"]
            .as_u64()
            .filter(|&n| n < size as u64)
            .context("bad offset")? as usize;
        let token = m["token"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 64)
            .context("bad token")?;
        let bytes = decode(&m["data"], PART)?;
        ensure!(bytes.len() == PART.min(size - offset), "partial chunk");
        let expires = std::time::Instant::now() + Duration::from_secs(90);
        if offset == 0 {
            self.0 = Some(Transfer {
                chat: chat.into(),
                token: token.into(),
                size,
                name: name(&m["name"])?,
                bytes: vec![],
                expires,
            });
        }
        let p = self.0.as_mut().context("no transfer")?;
        ensure!(
            p.chat == chat && p.token == token && p.size == size && offset == p.bytes.len(),
            "out of order"
        );
        p.bytes.extend(bytes);
        p.expires = expires;
        Ok(p.bytes.len())
    }
    pub fn finish(&mut self, chat: &str, m: &Value, home: &Home) -> Result<Vec<String>> {
        self.expire();
        let (file, data) = if m["op"] == "upload.send" {
            let p = self.0.as_ref().context("missing transfer")?;
            ensure!(
                p.chat == chat && m["token"] == p.token && p.bytes.len() == p.size,
                "incomplete transfer"
            );
            let p = self.0.take().unwrap();
            (p.name, p.bytes)
        } else if let Some(value) = m.get("upload") {
            (name(&value["name"])?, decode(&value["data"], 5 * PART)?)
        } else {
            return Ok(vec![]);
        };
        let folder = home.path().join("pasted");
        #[cfg(windows)]
        client::private::directory(&folder)?;
        #[cfg(unix)]
        match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                ensure!(folder.symlink_metadata()?.is_dir(), "invalid folder")
            }
            result => result?,
        }
        let path = folder.join(format!("{}-{file}", Uuid::new_v4().simple()));
        client::create_private(&path, &data)?;
        Ok(vec![client::place::wire(&path)])
    }
}

#[test]
fn phone_drops_an_idle_transfer_and_allows_only_a_fresh_start() {
    let home = super::tests::Sandbox::new();
    let mut upload = Upload::default();
    let part = json!({"name":format!("{} /shop.md","s".repeat(90)),"token":"one","size":1,"offset":0,"data":"eA=="});
    let send = json!({"op":"upload.send","token":"one"});
    let before = std::time::Instant::now();
    assert_eq!(upload.part("a", &part).unwrap(), 1);
    let transfer = upload.0.as_mut().unwrap();
    assert!(transfer.expires >= before + Duration::from_secs(90));
    assert!(transfer.expires <= std::time::Instant::now() + Duration::from_secs(90));
    transfer.expires = before;
    assert!(upload.finish("a", &send, &home.0).is_err());
    assert!(upload.0.is_none());
    upload.part("a", &part).unwrap();
    let file = upload.finish("a", &send, &home.0).unwrap();
    let name = Path::new(&file[0]).file_name().unwrap().to_str().unwrap();
    assert_eq!(name.len(), 32 + 1 + 60);
    assert!(name.ends_with("_shop.md"));
}
