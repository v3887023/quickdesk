use prost::{Enumeration, Message as ProstMessage, Oneof};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Enumeration)]
#[repr(i32)]
pub enum ConnType {
    DefaultConn = 0,
    FileTransfer = 1,
    PortForward = 2,
    Rdp = 3,
    ViewCamera = 4,
    Terminal = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Enumeration)]
#[repr(i32)]
pub enum NatType {
    UnknownNat = 0,
    Asymmetric = 1,
    Symmetric = 2,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct IdPk {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(bytes = "vec", tag = "2")]
    pub pk: Vec<u8>,
    #[prost(string, tag = "3")]
    pub dtls_fingerprint: String,
    #[prost(uint32, tag = "4")]
    pub kx_version: u32,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct RegisterPeer {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(int32, tag = "2")]
    pub serial: i32,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct RegisterPeerResponse {
    #[prost(bool, tag = "2")]
    pub request_pk: bool,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct RegisterPk {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(bytes = "vec", tag = "2")]
    pub uuid: Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    pub pk: Vec<u8>,
    #[prost(string, tag = "4")]
    pub old_id: String,
    #[prost(bool, tag = "5")]
    pub no_register_device: bool,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct RegisterPkResponse {
    #[prost(int32, tag = "1")]
    pub result: i32,
    #[prost(int32, tag = "2")]
    pub keep_alive: i32,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct PunchHole {
    #[prost(bytes = "vec", tag = "1")]
    pub socket_addr: Vec<u8>,
    #[prost(string, tag = "2")]
    pub relay_server: String,
    #[prost(enumeration = "NatType", tag = "3")]
    pub nat_type: i32,
    #[prost(int32, tag = "4")]
    pub udp_port: i32,
    #[prost(bool, tag = "5")]
    pub force_relay: bool,
    #[prost(int32, tag = "6")]
    pub upnp_port: i32,
    #[prost(bytes = "vec", tag = "7")]
    pub socket_addr_v6: Vec<u8>,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct PunchHoleSent {
    #[prost(bytes = "vec", tag = "1")]
    pub socket_addr: Vec<u8>,
    #[prost(string, tag = "2")]
    pub id: String,
    #[prost(string, tag = "3")]
    pub relay_server: String,
    #[prost(enumeration = "NatType", tag = "4")]
    pub nat_type: i32,
    #[prost(string, tag = "5")]
    pub version: String,
    #[prost(int32, tag = "6")]
    pub upnp_port: i32,
    #[prost(bytes = "vec", tag = "7")]
    pub socket_addr_v6: Vec<u8>,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct FetchLocalAddr {
    #[prost(bytes = "vec", tag = "1")]
    pub socket_addr: Vec<u8>,
    #[prost(string, tag = "2")]
    pub relay_server: String,
    #[prost(bytes = "vec", tag = "3")]
    pub socket_addr_v6: Vec<u8>,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct LocalAddr {
    #[prost(bytes = "vec", tag = "1")]
    pub socket_addr: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub local_addr: Vec<u8>,
    #[prost(string, tag = "3")]
    pub relay_server: String,
    #[prost(string, tag = "4")]
    pub id: String,
    #[prost(string, tag = "5")]
    pub version: String,
    #[prost(bytes = "vec", tag = "6")]
    pub socket_addr_v6: Vec<u8>,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct PunchHoleRequest {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(enumeration = "NatType", tag = "2")]
    pub nat_type: i32,
    #[prost(string, tag = "3")]
    pub licence_key: String,
    #[prost(enumeration = "ConnType", tag = "4")]
    pub conn_type: i32,
    #[prost(string, tag = "5")]
    pub token: String,
    #[prost(string, tag = "6")]
    pub version: String,
    #[prost(int32, tag = "7")]
    pub udp_port: i32,
    #[prost(bool, tag = "8")]
    pub force_relay: bool,
    #[prost(int32, tag = "9")]
    pub upnp_port: i32,
    #[prost(bytes = "vec", tag = "10")]
    pub socket_addr_v6: Vec<u8>,
    #[prost(string, tag = "11")]
    pub switch_code: String,
    #[prost(string, tag = "12")]
    pub webrtc_sdp_offer: String,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct PunchHoleResponse {
    #[prost(bytes = "vec", tag = "1")]
    pub socket_addr: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub pk: Vec<u8>,
    #[prost(int32, tag = "3")]
    pub failure: i32,
    #[prost(string, tag = "4")]
    pub relay_server: String,
    #[prost(oneof = "punch_hole_response::Union", tags = "5, 6")]
    pub union: Option<punch_hole_response::Union>,
    #[prost(string, tag = "7")]
    pub other_failure: String,
    #[prost(int32, tag = "8")]
    pub feedback: i32,
    #[prost(bool, tag = "9")]
    pub is_udp: bool,
    #[prost(int32, tag = "10")]
    pub upnp_port: i32,
    #[prost(bytes = "vec", tag = "11")]
    pub socket_addr_v6: Vec<u8>,
    #[prost(string, tag = "12")]
    pub webrtc_sdp_answer: String,
}

pub mod punch_hole_response {
    use prost::Oneof;
    #[derive(Clone, PartialEq, Oneof)]
    pub enum Union {
        #[prost(int32, tag = "5")]
        NatType(i32),
        #[prost(bool, tag = "6")]
        IsLocal(bool),
    }
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct RequestRelay {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub uuid: String,
    #[prost(bytes = "vec", tag = "3")]
    pub socket_addr: Vec<u8>,
    #[prost(string, tag = "4")]
    pub relay_server: String,
    #[prost(bool, tag = "5")]
    pub secure: bool,
    #[prost(string, tag = "6")]
    pub licence_key: String,
    #[prost(enumeration = "ConnType", tag = "7")]
    pub conn_type: i32,
    #[prost(string, tag = "8")]
    pub token: String,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct RelayResponse {
    #[prost(bytes = "vec", tag = "1")]
    pub socket_addr: Vec<u8>,
    #[prost(string, tag = "2")]
    pub uuid: String,
    #[prost(string, tag = "3")]
    pub relay_server: String,
    #[prost(oneof = "relay_response::Union", tags = "4, 5")]
    pub union: Option<relay_response::Union>,
    #[prost(string, tag = "6")]
    pub refuse_reason: String,
    #[prost(string, tag = "7")]
    pub version: String,
    #[prost(int32, tag = "9")]
    pub feedback: i32,
}

pub mod relay_response {
    use prost::Oneof;
    #[derive(Clone, PartialEq, Oneof)]
    pub enum Union {
        #[prost(string, tag = "4")]
        Id(String),
        #[prost(bytes = "vec", tag = "5")]
        Pk(Vec<u8>),
    }
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct OnlineRequest {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, repeated, tag = "2")]
    pub peers: Vec<String>,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct OnlineResponse {
    #[prost(bytes = "vec", tag = "1")]
    pub states: Vec<u8>,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct KeyExchange {
    #[prost(bytes = "vec", repeated, tag = "1")]
    pub keys: Vec<Vec<u8>>,
    #[prost(uint32, tag = "2")]
    pub version: u32,
    #[prost(bytes = "vec", tag = "3")]
    pub signed_params: Vec<u8>,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct RendezvousMessage {
    #[prost(
        oneof = "rendezvous_message::Union",
        tags = "6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 18, 19, 23, 24, 25"
    )]
    pub union: Option<rendezvous_message::Union>,
}

pub mod rendezvous_message {
    use super::*;
    #[derive(Clone, PartialEq, Oneof)]
    pub enum Union {
        #[prost(message, tag = "6")]
        RegisterPeer(RegisterPeer),
        #[prost(message, tag = "7")]
        RegisterPeerResponse(RegisterPeerResponse),
        #[prost(message, tag = "8")]
        PunchHoleRequest(PunchHoleRequest),
        #[prost(message, tag = "9")]
        PunchHole(PunchHole),
        #[prost(message, tag = "10")]
        PunchHoleSent(PunchHoleSent),
        #[prost(message, tag = "11")]
        PunchHoleResponse(PunchHoleResponse),
        #[prost(message, tag = "12")]
        FetchLocalAddr(FetchLocalAddr),
        #[prost(message, tag = "13")]
        LocalAddr(LocalAddr),
        #[prost(message, tag = "15")]
        RegisterPk(RegisterPk),
        #[prost(message, tag = "16")]
        RegisterPkResponse(RegisterPkResponse),
        #[prost(message, tag = "18")]
        RequestRelay(RequestRelay),
        #[prost(message, tag = "19")]
        RelayResponse(RelayResponse),
        #[prost(message, tag = "23")]
        OnlineRequest(OnlineRequest),
        #[prost(message, tag = "24")]
        OnlineResponse(OnlineResponse),
        #[prost(message, tag = "25")]
        KeyExchange(KeyExchange),
    }
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct SignedId {
    #[prost(bytes = "vec", tag = "1")]
    pub id: Vec<u8>,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct PublicKey {
    #[prost(bytes = "vec", tag = "1")]
    pub asymmetric_value: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub symmetric_value: Vec<u8>,
    #[prost(uint32, tag = "3")]
    pub kx_version: u32,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct TestDelay {
    #[prost(int64, tag = "1")]
    pub time: i64,
    #[prost(bool, tag = "2")]
    pub from_client: bool,
    #[prost(uint32, tag = "3")]
    pub last_delay: u32,
    #[prost(uint32, tag = "4")]
    pub target_bitrate: u32,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct Hash {
    #[prost(string, tag = "1")]
    pub salt: String,
    #[prost(string, tag = "2")]
    pub challenge: String,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct PortForward {
    #[prost(string, tag = "1")]
    pub host: String,
    #[prost(int32, tag = "2")]
    pub port: i32,
    #[prost(bool, tag = "3")]
    pub multiplex: bool,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct LoginRequest {
    #[prost(string, tag = "1")]
    pub username: String,
    #[prost(bytes = "vec", tag = "2")]
    pub password: Vec<u8>,
    #[prost(string, tag = "4")]
    pub my_id: String,
    #[prost(string, tag = "5")]
    pub my_name: String,
    #[prost(oneof = "login_request::Union", tags = "8")]
    pub union: Option<login_request::Union>,
    #[prost(uint64, tag = "10")]
    pub session_id: u64,
    #[prost(string, tag = "11")]
    pub version: String,
    #[prost(string, tag = "13")]
    pub my_platform: String,
    #[prost(bytes = "vec", tag = "14")]
    pub hwid: Vec<u8>,
}

pub mod login_request {
    use super::*;
    #[derive(Clone, PartialEq, Oneof)]
    pub enum Union {
        #[prost(message, tag = "8")]
        PortForward(PortForward),
    }
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct PeerInfo {
    #[prost(string, tag = "1")]
    pub username: String,
    #[prost(string, tag = "2")]
    pub hostname: String,
    #[prost(string, tag = "3")]
    pub platform: String,
    #[prost(string, tag = "7")]
    pub version: String,
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct LoginResponse {
    #[prost(oneof = "login_response::Union", tags = "1, 2")]
    pub union: Option<login_response::Union>,
}

pub mod login_response {
    use super::*;
    #[derive(Clone, PartialEq, Oneof)]
    pub enum Union {
        #[prost(string, tag = "1")]
        Error(String),
        #[prost(message, tag = "2")]
        PeerInfo(PeerInfo),
    }
}

#[derive(Clone, PartialEq, ProstMessage)]
pub struct Message {
    #[prost(oneof = "message::Union", tags = "3, 4, 5, 7, 8, 9, 25")]
    pub union: Option<message::Union>,
}

pub mod message {
    use super::*;
    #[derive(Clone, PartialEq, Oneof)]
    pub enum Union {
        #[prost(message, tag = "3")]
        SignedId(SignedId),
        #[prost(message, tag = "4")]
        PublicKey(PublicKey),
        #[prost(message, tag = "5")]
        TestDelay(TestDelay),
        #[prost(message, tag = "7")]
        LoginRequest(LoginRequest),
        #[prost(message, tag = "8")]
        LoginResponse(LoginResponse),
        #[prost(message, tag = "9")]
        Hash(Hash),
        #[prost(message, tag = "25")]
        PeerInfo(PeerInfo),
    }
}
