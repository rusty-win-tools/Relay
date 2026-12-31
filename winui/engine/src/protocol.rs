#[path = r"..\..\..\src\batch.rs"]
pub mod batch;
#[path = r"..\..\..\src\lan.rs"]
pub mod lan;
#[path = r"..\..\..\src\resume.rs"]
pub mod resume;
#[path = r"..\..\..\src\tls.rs"]
pub mod tls;
#[path = r"..\..\..\src\transfer.rs"]
pub mod transfer;

// Only this handoff type is needed from the classic UI's discovery service.
pub mod nearby {
    pub struct Incoming {
        pub stream: std::net::TcpStream,
        pub identity: std::sync::Arc<crate::tls::Identity>,
    }
}
