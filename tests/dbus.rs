//! Compatibility with newer D-Bus peers, independent of any desktop session.
#![cfg(unix)]

use zbus::{
    message::{Flags, Header},
    zvariant::{LE, Value, serialized::Context, to_bytes},
};

fn read(flags: u8, extra: Vec<(u8, Value<'_>)>) -> zbus::zvariant::Result<()> {
    let primary = (b'l', 1_u8, flags, 1_u8, 0_u32, 1_u32);
    let mut fields = vec![(3_u8, Value::new("Open"))];
    fields.extend(extra);
    fields.push((2, Value::new("org.example.Shop")));
    let data = to_bytes(Context::new_dbus(LE, 0), &(primary, fields))?;
    let (header, used) = data.deserialize::<Header>()?;
    assert_eq!(used, data.len());
    assert_eq!(header.member().unwrap().as_str(), "Open");
    assert_eq!(header.interface().unwrap().as_str(), "org.example.Shop");
    assert_eq!(header.primary().flags().bits(), Flags::NoAutoStart as u8);
    Ok(())
}

#[test]
fn keep_the_supported_flags_of_a_newer_peer() {
    read(0x82, vec![]).unwrap();
}

#[test]
fn read_known_fields_on_both_sides_of_extensions() {
    read(
        2,
        vec![(10, Value::new("future")), (250, Value::new(72_u64))],
    )
    .unwrap();
}

#[test]
fn reserved_code_and_mistyped_known_fields_stay_invalid() {
    read(2, vec![]).unwrap();
    assert!(read(2, vec![(0, Value::new("reserved"))]).is_err());
    assert!(read(2, vec![(5, Value::new("not a serial"))]).is_err());
}
