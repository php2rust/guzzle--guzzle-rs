//! The part of CurlFactory.php about the `sink` option.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlFactory.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::lazy_open_stream::LazyOpenStream;
use guzzle_psr7::utils::{stream_for, stream_from_value, try_fopen};
use guzzle_psr7::{HttpFactory, Request, diagnostic_value};
use php2rs_compatibility_tools::value::path::{dirname, to_path};
use php2rs_compatibility_tools::value::stream::Resource;
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use psr_http_factory::StreamFactoryInterface;
use psr_http_message::Stream;

use super::proxy::request_error;
use crate::exception::invalid_argument;
use crate::php::{error, from_thrown, get};
use crate::request_options::STREAM_FACTORY;

/// The stream for the response body: that of the `sink` option, or one of
/// the stream factory.
pub fn create(request: &Request, options: &PhpArray) -> Throws<Stream> {
    let factory = get(options, STREAM_FACTORY).filter(|factory| !matches!(factory, Value::Null));
    if let Some(factory) = factory {
        check_factory(factory)?;
    }
    match get(options, "sink") {
        None | Some(Value::Null) => {
            let resource = try_fopen(b"php://temp", b"w+").map_err(from_thrown)?;
            stream_of(factory, resource)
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

/// `requireStreamFactory($factory)`.
fn check_factory(factory: &Value) -> Throws<()> {
    let interface = "Psr\\Http\\Message\\StreamFactoryInterface";
    if matches!(factory, Value::Object(factory) if factory.instance_of(interface)) {
        return Ok(());
    }
    let message = format!("{STREAM_FACTORY} must be an instance of {interface}");
    Err(invalid_argument(message, 0, None))
}

/// `$streamFactory->createStreamFromResource($resource)`.
fn stream_of(factory: Option<&Value>, resource: Resource) -> Throws<Stream> {
    let Some(factory) = factory.and_then(Value::as_object) else {
        let stream = HttpFactory::new().create_stream_from_resource(resource);
        return stream.map_err(from_thrown);
    };
    let stream = factory.call_method("createStreamFromResource", &[Value::Resource(resource)]);
    let stream = stream.transpose().map_err(from_thrown)?;
    let stream = stream.as_ref().and_then(stream_from_value);
    stream.ok_or_else(|| {
        let message = "only guzzle-psr7's streams are supported as streams";
        error("LogicException", message)
    })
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
    let message = format!(
        "Directory {} does not exist for sink value of {}",
        diagnostic_value::escape(&directory),
        diagnostic_value::escape(file.as_bytes())
    );
    Err(request_error(message, request))
}
