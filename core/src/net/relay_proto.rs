//! What a Maya and a relay say to each other, as JSON text frames inside
//! the relay's TLS WebSocket. Every message carries `relay`, the version of
//! this protocol, so a Maya and a relay of different versions can tell.

use super::group::GroupCopy;
use serde::{Deserialize, Serialize};

/// The version of the relay protocol this build speaks.
pub const RELAY_VERSION: u32 = 1;

/// Where a group's relay is, and the account its Mayas share on it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RelayInfo {
    /// A host name with an optional `:port`, no scheme.
    pub address: String,
    /// The account name on the relay.
    pub account: String,
}

impl RelayInfo {
    /// Whether `other` is the same account on the same relay, however its
    /// address is spelled (`relay_link::canonical_address`).
    pub fn same(&self, other: &RelayInfo) -> bool {
        self.account == other.account && super::relay_link::canonical_address(&self.address) == super::relay_link::canonical_address(&other.address)
    }
}

/// The relay's WebSocket URL: always TLS, at the root.
pub fn relay_url(address: &str) -> String {
    format!("wss://{address}/")
}

/// One message, without its version. Its `Debug` hides `Login`'s password.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum RelayMsg {
    /// A Maya opens an account's first session with the account's password.
    Login { account: String, password: String },
    /// A Maya says which copy of the group it holds.
    Hello { account: String, version: u64 },
    /// A Maya hands the relay its copy of the group.
    Group { copy: GroupCopy },
    /// A Maya asks to be reachable through the relay.
    Reachable,
    /// A Maya asks to be put through to the Maya with this public key.
    Connect { key: String },
    /// The relay tells a Maya that the Maya with this key wants to connect.
    Incoming { id: String, key: String },
    /// A Maya takes the incoming connection `id`.
    Accept { id: String },
    /// A Maya asks the relay to drop its group and account.
    Forget,
    /// The main hands the main role on the relay to the member with this
    /// public key (Make main).
    Main { key: String },
    /// The relay accepted, and holds this version of the group.
    Ok { version: u64 },
    /// The relay refused, with a reason fit to show.
    Refused { reason: String },
    /// A keep-alive.
    Ping,
}

impl std::fmt::Debug for RelayMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RelayMsg::Login { account, .. } => f.debug_struct("Login").field("account", account).field("password", &"***").finish(),
            RelayMsg::Hello { account, version } => f.debug_struct("Hello").field("account", account).field("version", version).finish(),
            RelayMsg::Group { copy } => f.debug_struct("Group").field("copy", copy).finish(),
            RelayMsg::Reachable => f.write_str("Reachable"),
            RelayMsg::Connect { key } => f.debug_struct("Connect").field("key", key).finish(),
            RelayMsg::Incoming { id, key } => f.debug_struct("Incoming").field("id", id).field("key", key).finish(),
            RelayMsg::Accept { id } => f.debug_struct("Accept").field("id", id).finish(),
            RelayMsg::Forget => f.write_str("Forget"),
            RelayMsg::Main { key } => f.debug_struct("Main").field("key", key).finish(),
            RelayMsg::Ok { version } => f.debug_struct("Ok").field("version", version).finish(),
            RelayMsg::Refused { reason } => f.debug_struct("Refused").field("reason", reason).finish(),
            RelayMsg::Ping => f.write_str("Ping"),
        }
    }
}

/// A message as it goes on the wire: the version, then the message.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Envelope {
    /// The relay protocol version of the sender.
    pub relay: u32,
    #[serde(flatten)]
    pub msg: RelayMsg,
}

/// Why `decode` gave no message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoded {
    /// Well-formed JSON from a Maya or relay speaking another version.
    OtherVersion(u32),
    /// Not a message of this protocol.
    Malformed,
}

/// `msg` as a text frame, stamped with `RELAY_VERSION`.
pub fn encode(msg: &RelayMsg) -> String {
    serde_json::to_string(&Envelope { relay: RELAY_VERSION, msg: msg.clone() }).expect("a relay message is plain data")
}

/// The message in a text frame. A message of another version is told apart
/// from garbage, since only its version is read then.
pub fn decode(text: &str) -> Result<RelayMsg, Decoded> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| Decoded::Malformed)?;
    let version = value.get("relay").and_then(|v| v.as_u64()).and_then(|v| u32::try_from(v).ok()).ok_or(Decoded::Malformed)?;
    if version != RELAY_VERSION {
        return Err(Decoded::OtherVersion(version));
    }
    serde_json::from_value::<Envelope>(value).map(|e| e.msg).map_err(|_| Decoded::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_carries_the_version_and_round_trips() {
        for m in [
            RelayMsg::Login { account: "a".into(), password: "p".into() },
            RelayMsg::Hello { account: "a".into(), version: 3 },
            RelayMsg::Group { copy: GroupCopy::default() },
            RelayMsg::Reachable,
            RelayMsg::Connect { key: "k".into() },
            RelayMsg::Incoming { id: "1".into(), key: "k".into() },
            RelayMsg::Accept { id: "1".into() },
            RelayMsg::Forget,
            RelayMsg::Main { key: "k".into() },
            RelayMsg::Ok { version: 7 },
            RelayMsg::Refused { reason: "no".into() },
            RelayMsg::Ping,
        ] {
            let text = encode(&m);
            assert!(text.contains("\"relay\":1"), "{text}");
            assert_eq!(decode(&text).unwrap(), m);
        }
    }

    #[test]
    fn the_wire_shape_is_flat_and_camel_cased() {
        let text = encode(&RelayMsg::Incoming { id: "1".into(), key: "k".into() });
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v, serde_json::json!({"relay": 1, "t": "incoming", "id": "1", "key": "k"}));
    }

    #[test]
    fn another_version_is_told_apart_from_garbage() {
        assert_eq!(decode(r#"{"relay":2,"t":"reachable"}"#), Err(Decoded::OtherVersion(2)));
        assert_eq!(decode(r#"{"relay":2,"t":"somethingNew","x":1}"#), Err(Decoded::OtherVersion(2)));
        assert_eq!(decode("nope"), Err(Decoded::Malformed));
        assert_eq!(decode(r#"{"t":"reachable"}"#), Err(Decoded::Malformed), "no version");
        assert_eq!(decode(r#"{"relay":1,"t":"somethingNew"}"#), Err(Decoded::Malformed), "unknown message");
    }

    #[test]
    fn debug_never_shows_the_login_password() {
        let m = RelayMsg::Login { account: "tiago".into(), password: "hunter2 hunter2".into() };
        let shown = format!("{m:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("tiago") && shown.contains("***"), "{shown}");
        let wrapped = format!("{:?}", Envelope { relay: 1, msg: m });
        assert!(!wrapped.contains("hunter2"), "{wrapped}");
        assert_eq!(format!("{:?}", RelayMsg::Accept { id: "7".into() }), r#"Accept { id: "7" }"#);
        assert_eq!(format!("{:?}", RelayMsg::Ping), "Ping");
        assert_eq!(format!("{:?}", RelayMsg::Main { key: "k".into() }), r#"Main { key: "k" }"#);
    }

    #[test]
    fn main_goes_on_the_wire_with_its_key() {
        let text = encode(&RelayMsg::Main { key: "k".into() });
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v, serde_json::json!({"relay": 1, "t": "main", "key": "k"}));
        assert_eq!(decode(&text).unwrap(), RelayMsg::Main { key: "k".into() });
    }

    #[test]
    fn relay_url_is_wss() {
        assert_eq!(relay_url("relay.example.com"), "wss://relay.example.com/");
        assert_eq!(relay_url("relay.example.com:8443"), "wss://relay.example.com:8443/");
    }
}
