//! The part of CurlFactory.php about the `sink` option.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlFactory.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::lazy_open_stream::LazyOpenStream;
use guzzle_psr7::uri_redactor::redact_user_info_in_filename;
use guzzle_psr7::utils::{stream_for, stream_from_value, try_fopen};
use guzzle_psr7::{Request, diagnostic_value};
use php2rs_compatibility_tools::value::path::{dirname, to_path};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use psr_http_message::Stream;

use super::proxy::request_error;
use crate::factory::StreamFactory;
use crate::php::{from_thrown, get};

/// The stream for the response body: that of the `sink` option, or one of
/// the stream factory.
pub fn create(request: &Request, options: &PhpArray) -> Throws<Stream> {
    let factory = StreamFactory::require(options)?;
    match get(options, "sink") {
        None | Some(Value::Null) => {
            let resource = try_fopen(b"php://temp", b"w+").map_err(from_thrown)?;
            factory.create_stream_from_resource(resource)
        }
        Some(Value::Resource(resource)) => {
            let stream = stream_for(resource.clone().into(), &PhpArray::new());
            stream.map(|stream| keep_open(&stream)).map_err(from_thrown)
        }
        Some(Value::String(file)) => lazy_file(request, file),
        Some(sink) => stream_from_value(sink).map_or_else(
            || stream_for(sink.clone().into(), &PhpArray::new()).map_err(from_thrown),
            Ok,
        ),
    }
}

/// `streamForResourceSink($stream)`: closing the body lets go of the
/// caller's resource and leaves it open.
fn keep_open(stream: &Stream) -> Stream {
    let detached = Stream::clone(stream);
    let close = move || {
        let _ = detached.detach();
        Ok(())
    };
    FnStream::decorate(stream, FnMethods::new().close(close))
}

fn lazy_file(request: &Request, file: &PhpString) -> Throws<Stream> {
    let directory = dirname(file.as_bytes());
    if to_path(&directory).is_some_and(|path| path.is_dir()) {
        return Ok(LazyOpenStream::new(file.as_bytes(), b"w+"));
    }
    let safe_file = redact_user_info_in_filename(file.as_bytes(), file.as_bytes());
    let message = format!(
        "Directory {} does not exist for sink value of {}",
        diagnostic_value::escape(&dirname(&safe_file)),
        diagnostic_value::escape(&safe_file)
    );
    Err(request_error(message, request))
}
