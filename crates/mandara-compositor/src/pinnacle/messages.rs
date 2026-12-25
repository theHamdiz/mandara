//! The few messages Mandara exchanges with Pinnacle, written for this
//! driver: only the fields it reads or sends, by their numbers on the wire.
//! Unknown fields are skipped, as protobuf intends, so a newer Pinnacle
//! keeps working.

/// `SetOrToggle`: flip it.
pub const TOGGLE: i32 = 3;
/// `StreamControl`: send the next signal.
pub const READY: i32 = 1;

/// `LayoutMode`.
pub const MODE_FLOATING: i32 = 2;
pub const MODE_FULLSCREEN: i32 = 3;

pub const TAGS: &str = "/pinnacle.tag.v1.TagService/";
pub const WINDOWS: &str = "/pinnacle.window.v1.WindowService/";
pub const OUTPUTS: &str = "/pinnacle.output.v1.OutputService/";
pub const SIGNALS: &str = "/pinnacle.signal.v1.SignalService/";
pub const INPUT: &str = "/pinnacle.input.v1.InputService/";
pub const COMPOSITOR: &str = "/pinnacle.v1.PinnacleService/";

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Empty {}

/// Asks about one tag or window.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Id {
    #[prost(uint32, tag = "1")]
    pub id: u32,
}

/// Asks about one output, and any answer that is one text.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Text {
    #[prost(string, tag = "1")]
    pub text: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Ids {
    #[prost(uint32, repeated, tag = "1")]
    pub ids: Vec<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Texts {
    #[prost(string, repeated, tag = "1")]
    pub texts: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Flag {
    #[prost(bool, tag = "1")]
    pub on: bool,
}

/// An enum's number.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Number {
    #[prost(int32, tag = "1")]
    pub value: i32,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Scale {
    #[prost(float, tag = "1")]
    pub scale: f32,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Point {
    #[prost(int32, tag = "1")]
    pub x: i32,
    #[prost(int32, tag = "2")]
    pub y: i32,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct Size {
    #[prost(uint32, tag = "1")]
    pub width: u32,
    #[prost(uint32, tag = "2")]
    pub height: u32,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct MaybePoint {
    #[prost(message, optional, tag = "1")]
    pub point: Option<Point>,
}

#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct MaybeSize {
    #[prost(message, optional, tag = "1")]
    pub size: Option<Size>,
}

/// `tag.SetActive`: `value` is a `SetOrToggle`.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct SetTagActive {
    #[prost(uint32, tag = "1")]
    pub tag: u32,
    #[prost(int32, tag = "2")]
    pub value: i32,
}

/// `window.MoveToTag`, and `window.SetTag` with a `SetOrToggle`.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct WindowTag {
    #[prost(uint32, tag = "1")]
    pub window: u32,
    #[prost(uint32, tag = "2")]
    pub tag: u32,
    #[prost(int32, tag = "3")]
    pub value: i32,
}

/// `input.SwitchXkbLayout`: the next one.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct NextLayout {
    #[prost(message, optional, tag = "1")]
    pub next: Option<Empty>,
}

/// `TagActive` and `WindowLayoutModeChanged`. The other signals about a tag
/// or window are read as an [`Id`]: their second field, if any, is a text.
#[derive(Clone, PartialEq, prost::Message)]
pub struct IdSignal {
    #[prost(uint32, tag = "1")]
    pub id: u32,
    /// `TagActive`: on; `WindowLayoutModeChanged`: the mode.
    #[prost(int32, tag = "2")]
    pub value: i32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TitleSignal {
    #[prost(uint32, tag = "1")]
    pub id: u32,
    #[prost(string, tag = "2")]
    pub title: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct BindInfos {
    #[prost(message, repeated, tag = "1")]
    pub infos: Vec<BindInfo>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct BindInfo {
    #[prost(message, optional, tag = "2")]
    pub bind: Option<Bind>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Bind {
    /// Shift, Ctrl, Alt, Super, ISO level 3 and 5, from 1.
    #[prost(int32, repeated, tag = "1")]
    pub mods: Vec<i32>,
    #[prost(string, optional, tag = "3")]
    pub layer: Option<String>,
    #[prost(message, optional, tag = "4")]
    pub properties: Option<BindProperties>,
    #[prost(message, optional, tag = "6")]
    pub key: Option<BindKey>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct BindProperties {
    #[prost(string, optional, tag = "1")]
    pub group: Option<String>,
    #[prost(string, optional, tag = "2")]
    pub description: Option<String>,
    #[prost(bool, optional, tag = "3")]
    pub quit: Option<bool>,
    #[prost(bool, optional, tag = "4")]
    pub reload: Option<bool>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct BindKey {
    #[prost(uint32, optional, tag = "1")]
    pub code: Option<u32>,
    #[prost(string, optional, tag = "2")]
    pub name: Option<String>,
}

#[cfg(test)]
mod tests {
    use prost::Message as _;

    use super::*;

    #[test]
    fn messages_have_the_wire_shape_pinnacle_reads() {
        // Hand-assembled protobuf: field << 3 | wire type.
        assert_eq!(WindowTag { window: 5, tag: 300, value: TOGGLE }.encode_to_vec(), [0x08, 5, 0x10, 0xac, 0x02, 0x18, 3]);
        assert_eq!(NextLayout { next: Some(Empty {}) }.encode_to_vec(), [0x0a, 0]);
        assert_eq!(Ids::decode(&[0x0a, 3, 0, 1, 2][..]).unwrap().ids, [0, 1, 2]);
        assert_eq!(MaybePoint::decode(&[][..]).unwrap().point, None);
        let at = MaybePoint::decode(&[0x0a, 13, 0x08, 0x80, 0xf0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01, 0x10, 5][..]).unwrap();
        assert_eq!(at.point, Some(Point { x: -2048, y: 5 }));
        // A newer server's extra field 9 is skipped.
        assert!(Flag::decode(&[0x08, 1, 0x4a, 1, b'x'][..]).unwrap().on);
        assert_eq!(TitleSignal::decode(&[0x08, 7, 0x12, 2, b'h', b'i', 0x1a, 1, b'a'][..]).unwrap(), TitleSignal { id: 7, title: "hi".into() });
    }
}
