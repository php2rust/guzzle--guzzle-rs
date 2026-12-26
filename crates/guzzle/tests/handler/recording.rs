//! A factory that notes the releases of its handles.
//!
//! Upstream: none

use std::sync::{Arc, Mutex};

use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::{CurlFactory, CurlFactoryInterface};
use php2rs_guzzle_guzzle::handler::easy_handle::EasyRef;
use php2rs_guzzle_guzzle::php::callable;

/// What happened, in order.
#[derive(Clone, Default)]
pub struct Events(Arc<Mutex<Vec<&'static str>>>);

impl Events {
    /// Notes an event.
    pub fn push(&self, event: &'static str) {
        self.0.lock().unwrap().push(event);
    }

    /// `assertSame($expected, $events)`.
    #[track_caller]
    pub fn assert(&self, expected: &[&str]) {
        assert_eq!(*self.0.lock().unwrap(), expected);
    }

    /// A callback that notes the event.
    pub fn callback(&self, event: &'static str) -> Value {
        let events = self.clone();
        callable(move |_| {
            events.push(event);
            Ok(Value::Null)
        })
    }

    /// A callback that notes the event and throws.
    pub fn throwing(&self, event: &'static str, thrown: &Value) -> Value {
        let (events, thrown) = (self.clone(), thrown.clone());
        callable(move |_| {
            events.push(event);
            Err(thrown.clone())
        })
    }
}

/// `self::recordingHandleFactory($events)`.
pub struct RecordingFactory {
    events: Events,
    factory: CurlFactory,
}

impl CurlFactoryInterface for RecordingFactory {
    fn create(&self, request: &Request, options: &PhpArray) -> Throws<EasyRef> {
        self.factory.create(request, options)
    }

    fn release(&self, easy: &EasyRef) -> Throws<()> {
        self.events.push("release");
        self.factory.release(easy)
    }
}

/// A [`RecordingFactory`] of a `new CurlFactory(1)`.
pub fn recording_factory(events: &Events) -> RecordingFactory {
    RecordingFactory {
        events: events.clone(),
        factory: CurlFactory::new(1),
    }
}
