//! Port of TransferStats.php: the request, the response and the handler
//! statistics of one transfer, as an `on_stats` callback gets them.
//!
//! Upstream: guzzlehttp/guzzle src/TransferStats.php

use guzzle_psr7::{Request, Response};
use php_value::{Key, PhpArray, PhpString, Value};
use psr_http_message::{RequestInterface, Uri as PsrUri};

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
