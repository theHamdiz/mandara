//! RUSTSEC-2026-0724 (`vendor/zbus`, patch 1): a message with a header field
//! or a flag zbus doesn't know is read like any other, where one used to end
//! the connection.

use zbus::Message;
use zbus::zvariant::serialized::{Context, Data};
use zbus::zvariant::{Endian, Error};

/// A little-endian method call to `/` of member `m`, with `flags` and, last
/// in its header, `field`.
fn message(flags: u8, field: &[u8]) -> Result<Message, zbus::Error> {
    let mut fields = vec![1, 1, b'o', 0, 1, 0, 0, 0, b'/', 0, 0, 0, 0, 0, 0, 0];
    fields.extend([3, 1, b's', 0, 1, 0, 0, 0, b'm', 0]);
    if !field.is_empty() {
        fields.resize(fields.len().next_multiple_of(8), 0);
        fields.extend(field);
    }
    let mut bytes = vec![b'l', 1, flags, 1];
    bytes.extend(0u32.to_le_bytes());
    bytes.extend(7u32.to_le_bytes());
    bytes.extend(u32::try_from(fields.len()).unwrap().to_le_bytes());
    bytes.extend(fields);
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    // SAFETY: every value above is encoded as the D-Bus specification says.
    unsafe { Message::from_bytes(Data::new(bytes, Context::new_dbus(Endian::Little, 0))) }
}

fn read(message: &Message) -> (String, String) {
    let header = message.header();
    (header.path().unwrap().to_string(), header.member().unwrap().to_string())
}

#[test]
fn a_header_field_with_an_unknown_code_is_ignored() {
    let known = message(0, &[]).unwrap();
    assert_eq!(read(&known), ("/".into(), "m".into()));
    // A number, a string and an array of them, under codes past the last one.
    for field in [
        &[10, 1, b'u', 0, 9, 0, 0, 0][..],
        &[200, 1, b's', 0, 2, 0, 0, 0, b'h', b'i', 0][..],
        &[255, 2, b'a', b'y', 0, 0, 0, 0, 2, 0, 0, 0, 5, 6][..],
    ] {
        let msg = message(0, field).unwrap_or_else(|e| panic!("field {}: {e}", field[0]));
        assert_eq!(read(&msg), read(&known));
    }
}

#[test]
fn an_unknown_flag_is_ignored_and_the_known_ones_stay() {
    let flags = message(0xf8 | 0x1, &[]).unwrap().primary_header().flags();
    assert_eq!(flags, zbus::message::Flags::NoReplyExpected);
}

#[test]
fn field_code_zero_stays_an_error() {
    let refused = message(0, &[0, 1, b'u', 0, 9, 0, 0, 0]);
    let Err(zbus::Error::Variant(Error::Message(why))) = refused else { panic!("{refused:?}") };
    assert!(why.contains("the code of a header field"), "{why}");
}
