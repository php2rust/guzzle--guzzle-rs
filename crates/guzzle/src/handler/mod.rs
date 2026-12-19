//! The handlers and handler helpers of src/Handler/.
//!
//! Upstream: none

pub mod chunked_body_stream;
pub mod clock;
pub mod deadline_source_stream;
pub mod declared_length_stream;
pub mod encoded_body_stream;
pub mod header_processor;
pub mod host_validator;
pub mod inflate_body_stream;
pub mod mock_handler;
pub mod protocols;
pub mod proxy_env;
pub mod request_framing;
mod stream_methods;
pub mod transfer_byte_counter;
pub mod transport_stream;
pub mod uri_diagnostic;

pub use mock_handler::MockHandler;
