//! The handlers and handler helpers of src/Handler/.
//!
//! Upstream: none

pub mod chunked_body_stream;
pub mod clock;
pub mod curl_factory;
#[doc(hidden)]
pub mod curl_functions;
pub mod curl_handler;
pub mod curl_multi_handler;
pub mod curl_share_handle_state;
pub mod curl_version;
pub mod deadline_source_stream;
pub mod debug_resource;
mod dechunked_resource;
pub mod declared_length_stream;
pub mod easy_handle;
pub mod encoded_body_stream;
pub mod header_processor;
pub mod host_validator;
pub mod inflate_body_stream;
pub mod mock_handler;
pub mod protocols;
pub mod proxy;
pub mod proxy_env;
mod proxy_tls;
pub mod request_framing;
pub mod stream_handler;
mod stream_methods;
pub mod stream_tls_session_cache;
pub mod timeout;
pub mod tls_groups;
pub mod tls_version;
pub mod transfer_byte_counter;
pub mod transport_stream;
pub mod uri_diagnostic;

pub use curl_handler::CurlHandler;
pub use curl_multi_handler::CurlMultiHandler;
pub use mock_handler::MockHandler;
pub use stream_handler::StreamHandler;
pub use stream_tls_session_cache::StreamTlsSessionCache;
