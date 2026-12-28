//! Keeps requests away from proxy tunnels made with other credentials.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlMultiHandler.php

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::curl::constants::{CURLOPT_FORBID_REUSE, CURLOPT_FRESH_CONNECT};
use php2rs_compatibility_tools::curl::curl_multi_close;
use php2rs_compatibility_tools::value::Value;

use super::super::curl_functions;
use super::super::easy_handle::EasyRef;
use super::CurlMultiHandler;
use crate::exception::{TransferClass, TransferException};
use crate::php::from_thrown;

/// `PROXY_TUNNEL_ISOLATION_OPTIONS`.
const ISOLATION_OPTIONS: [(i64, &str); 2] = [
    (CURLOPT_FRESH_CONNECT, "CURLOPT_FRESH_CONNECT"),
    (CURLOPT_FORBID_REUSE, "CURLOPT_FORBID_REUSE"),
];

/// `new RequestException($message, $easy->request, 0, $previous)`.
pub(super) fn request_error(easy: &EasyRef, message: &str, previous: Option<Value>) -> Value {
    let request = easy.lock().request.clone();
    TransferException::new(TransferClass::Request, message, request, 0, previous).into_value()
}

impl CurlMultiHandler {
    /// Makes the connections of the multi handle safe for a request whose
    /// proxy tunnels are not those it may have.
    #[doc(hidden)]
    pub fn apply_proxy_tunnel_ownership(&self, easy: &EasyRef) -> Throws<()> {
        let Some(signature) = easy.lock().proxy_tunnel_signature.clone() else {
            return Ok(());
        };
        let multi = {
            let mut state = self.state();
            if state.tunnel_owner.as_ref() == Some(&signature) {
                return Ok(());
            }
            if state.tunnel_owner.is_none() {
                // There are no tunnels yet
                state.tunnel_owner = Some(signature);
                return Ok(());
            }
            let is_idle = state.handles.is_empty()
                && state.exec_depth == 0
                && state.message_depth == 0
                && state.deferred_cancels.is_empty()
                && state.deferred_close.is_none();
            if !is_idle {
                drop(state);
                return isolate(easy);
            }
            // A new multi handle has no connections
            state.tunnel_owner = Some(signature);
            let multi = state.multi_handle.take();
            if multi.is_some() {
                state.active = 0;
            }
            multi
        };
        multi.map_or(Ok(()), |multi| {
            curl_multi_close(&multi).map_err(from_thrown)
        })
    }

    /// Isolates a request when one with other tunnels is running.
    #[doc(hidden)]
    pub fn isolate_from_foreign_active_proxy_tunnel(&self, easy: &EasyRef) -> Throws<()> {
        let Some(signature) = easy.lock().proxy_tunnel_signature.clone() else {
            return Ok(());
        };
        let is_alone = {
            let state = self.state();
            state
                .active_tunnels
                .values()
                .all(|active| *active == signature)
        };
        if is_alone { Ok(()) } else { isolate(easy) }
    }

    /// `markProxyTunnelActive($id, $easy)`.
    #[doc(hidden)]
    pub fn mark_proxy_tunnel_active(&self, id: i64, easy: &EasyRef) {
        let signature = easy.lock().proxy_tunnel_signature.clone();
        if let Some(signature) = signature {
            self.state().active_tunnels.insert(id, signature);
        }
    }

    /// `unmarkProxyTunnelActiveById($id)`.
    #[doc(hidden)]
    pub fn unmark_proxy_tunnel_active(&self, id: i64) {
        self.state().active_tunnels.shift_remove(&id);
    }
}

/// The transfer gets a connection of its own.
fn isolate(easy: &EasyRef) -> Throws<()> {
    let handle = easy.lock().handle()?.clone();
    for (option, name) in ISOLATION_OPTIONS {
        let refused = |previous| {
            let message = format!(
                "Unable to apply the {name} cURL option required to isolate the transfer from \
                 foreign proxy tunnel connections."
            );
            request_error(easy, &message, previous)
        };
        match curl_functions::curl_setopt(&handle, option, &Value::Bool(true)) {
            Ok(true) => {}
            Ok(false) => return Err(refused(None)),
            Err(e) => return Err(refused(Some(e))),
        }
    }
    Ok(())
}
