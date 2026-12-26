//! Port of TransferStats.php: the request, the response and the handler
//! statistics of one transfer, as an `on_stats` callback gets them.
//!
//! Upstream: guzzlehttp/guzzle src/TransferStats.php

use std::fmt;

use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpObject, PhpString, Thrown, Value};
use psr_http_message::{RequestInterface, Uri as PsrUri};

use crate::php::{request_value, response_value};

/// `GuzzleHttp\TransferStats`.
#[derive(Clone)]
pub struct TransferStats {
    request: Request,
    response: Option<Response>,
    transfer_time: Option<f64>,
    handler_error_data: Value,
    handler_stats: PhpArray,
}

impl TransferStats {
    /// `new TransferStats($request, $response, $transferTime,
    /// $handlerErrorData, $handlerStats)`.
    pub const fn new(
        request: Request,
        response: Option<Response>,
        transfer_time: Option<f64>,
        handler_error_data: Value,
        handler_stats: PhpArray,
    ) -> Self {
        Self {
            request,
            response,
            transfer_time,
            handler_error_data,
            handler_stats,
        }
    }

    /// `getRequest()`.
    pub const fn get_request(&self) -> &Request {
        &self.request
    }

    /// `getResponse()`.
    pub const fn get_response(&self) -> Option<&Response> {
        self.response.as_ref()
    }

    /// `hasResponse()`.
    pub const fn has_response(&self) -> bool {
        self.response.is_some()
    }

    /// `getHandlerErrorData()`.
    pub const fn get_handler_error_data(&self) -> &Value {
        &self.handler_error_data
    }

    /// `getEffectiveUri()`: the URI of the request.
    pub fn get_effective_uri(&self) -> PsrUri {
        self.request.get_uri()
    }

    /// `getTransferTime()`.
    pub const fn get_transfer_time(&self) -> Option<f64> {
        self.transfer_time
    }

    /// `getHandlerStats()`.
    pub const fn get_handler_stats(&self) -> &PhpArray {
        &self.handler_stats
    }

    /// `getHandlerStat($stat)`: the statistic, or null.
    pub fn get_handler_stat(&self, stat: &[u8]) -> Value {
        self.handler_stats
            .get(&Key::from(PhpString::from(stat)))
            .cloned()
            .unwrap_or_default()
    }
}

impl fmt::Debug for TransferStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransferStats")
            .field("transfer_time", &self.transfer_time)
            .finish_non_exhaustive()
    }
}

impl TransferStats {
    /// `GuzzleHttp\TransferStats`.
    pub const CLASS: &'static str = "GuzzleHttp\\TransferStats";

    /// The statistics as a PHP object, as `on_stats` callbacks get them.
    pub fn into_value(self) -> Value {
        Value::new_object(self)
    }
}

impl PhpObject for TransferStats {
    fn class(&self) -> &str {
        Self::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        Some(Ok(match name.to_ascii_lowercase().as_str() {
            "getrequest" => request_value(self.request.clone()),
            "getresponse" => self.response.clone().map_or(Value::Null, response_value),
            "hasresponse" => Value::Bool(self.has_response()),
            "gethandlererrordata" => self.handler_error_data.clone(),
            "gettransfertime" => self.transfer_time.map_or(Value::Null, Value::Float),
            "gethandlerstats" => Value::Array(self.handler_stats.clone()),
            "gethandlerstat" => {
                let stat = arguments
                    .first()
                    .and_then(Value::to_php_string)
                    .unwrap_or_default();
                self.get_handler_stat(stat.as_bytes())
            }
            _ => return None,
        }))
    }
}

/// The [`TransferStats`] a PHP value holds.
pub fn as_transfer_stats(value: &Value) -> Option<&TransferStats> {
    match value {
        Value::Object(o) => o.downcast_ref::<TransferStats>(),
        _ => None,
    }
}
