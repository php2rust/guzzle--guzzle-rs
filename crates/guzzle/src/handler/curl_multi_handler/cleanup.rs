//! Cancelling, closing, and the work that waits until libcurl has
//! returned from its callbacks.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlMultiHandler.php

use std::mem;

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::curl::{CurlHandle, curl_multi_close, curl_multi_remove_handle};
use php2rs_compatibility_tools::value::Value;

use super::super::curl_factory::{CurlFactory, clear_callbacks};
use super::super::easy_handle::EasyRef;
use super::{
    Cancel, Close, CurlMultiHandler, Entry, Phase, Token, failure, handler_closed, is_pending,
};
use crate::php::from_thrown;

/// `captureFailure()`: the first failure counts.
fn capture(failure: &mut Option<Value>, result: Throws<()>) {
    if let Err(e) = result {
        failure.get_or_insert(e);
    }
}

/// `disposeEasyHandle($easy)`.
fn dispose(easy: &EasyRef) -> Throws<()> {
    let handle = easy.lock().handle.take();
    handle.map_or(Ok(()), |handle| clear_callbacks(&handle))
}

/// Rejects the promises of the transfers that an exception interrupted.
pub(super) fn reject_interrupted(entries: &[Entry], previous: &Value) -> Throws<()> {
    let message = "A throwable interrupted the cURL multi handler before it finished the \
                   transfer; PHP skips cURL callbacks while a throwable is pending.";
    for entry in entries {
        if is_pending(&*entry.deferred) {
            let failure = failure(&entry.easy, message, Some(previous.clone()));
            entry.deferred.reject(failure)?;
        }
    }
    Ok(())
}

impl CurlMultiHandler {
    /// `close()`: ends every transfer; its promise is rejected with a
    /// `HandlerClosedException`. The handler cannot be used any more.
    pub fn close(&self) -> Throws<()> {
        self.close_by(Close::Explicit)
    }

    /// `__destruct()`, which does not throw.
    #[doc(hidden)]
    pub fn destruct(&self) {
        let _ = self.close_by(Close::Destructor);
    }

    fn close_by(&self, by: Close) -> Throws<()> {
        let is_busy = {
            let mut state = self.state();
            if state.phase != Phase::Open {
                return Ok(());
            }
            state.phase = Phase::Closing;
            state.exec_depth > 0 || state.message_depth > 0
        };
        let mut failure = None;
        if is_busy {
            self.defer_close(by, &mut failure);
        } else {
            self.cleanup_pending_transfers(by, &mut failure);
            self.free_handles(&mut failure);
        }
        match failure {
            Some(failure) if by == Close::Explicit => Err(failure),
            _ => Ok(()),
        }
    }

    /// Takes every request out of the handler.
    fn take_requests(&self) -> Vec<(i64, Entry)> {
        let mut state = self.state();
        state.delays.clear();
        state.deferred_adds.clear();
        mem::take(&mut state.handles).into_iter().collect()
    }

    fn defer_close(&self, by: Close, failure: &mut Option<Value>) {
        {
            let mut state = self.state();
            if state.deferred_close != Some(Close::Explicit) {
                state.deferred_close = Some(by);
            }
        }
        for (id, entry) in self.take_requests() {
            self.defer_cancel(id, &entry);
            reject_closed(&entry, by, failure);
        }
    }

    fn defer_cancel(&self, id: i64, entry: &Entry) {
        let cancel = Cancel {
            easy: entry.easy.clone(),
            attached: entry.attached,
        };
        let replaced = self.state().deferred_cancels.insert(id, cancel);
        drop(replaced);
    }

    /// Frees the multi handle and the handler's own factory: the handler
    /// is closed.
    fn free_handles(&self, failure: &mut Option<Value>) {
        let multi = self.state().multi_handle.take();
        if let Some(multi) = multi {
            capture(failure, curl_multi_close(&multi).map_err(from_thrown));
        }
        capture(
            failure,
            self.own_factory().map_or(Ok(()), CurlFactory::close),
        );
        self.finish_close();
    }

    fn finish_close(&self) {
        let dropped = {
            let mut state = self.state();
            let requests = mem::take(&mut state.handles);
            let cancels = mem::take(&mut state.deferred_cancels);
            state.delays.clear();
            state.deferred_adds.clear();
            state.active_tunnels.clear();
            state.active = 0;
            state.deferred_close = None;
            state.phase = Phase::Closed;
            (requests, cancels, state.share.take())
        };
        // Their callbacks may own anything, also this handler
        drop(dropped);
    }

    /// Takes a request out of the handler.
    pub(super) fn take_request(&self, id: i64) -> Option<Entry> {
        let mut state = self.state();
        state.delays.shift_remove(&id);
        state.deferred_adds.shift_remove(&id);
        state.handles.shift_remove(&id)
    }

    /// `discardPendingRequest()`, after a failure that counts more than
    /// one of this.
    pub(super) fn discard_pending_request(&self, id: i64, easy: &EasyRef) {
        let entry = self.take_request(id);
        let _ = dispose(easy);
        drop(entry);
    }

    fn cleanup_pending_transfers(&self, by: Close, failure: &mut Option<Value>) {
        for (id, entry) in self.take_requests() {
            if entry.attached {
                capture(failure, self.remove_easy(id, &entry.easy));
            }
            reject_closed(&entry, by, failure);
            capture(failure, dispose(&entry.easy));
        }
    }

    /// Takes a transfer out of the multi handle, when both are there.
    fn remove_easy(&self, id: i64, easy: &EasyRef) -> Throws<()> {
        let handle = easy.lock().handle.clone();
        match handle {
            Some(handle) if self.state().multi_handle.is_some() => {
                self.remove_handle_from_multi(id, &handle)
            }
            _ => Ok(()),
        }
    }

    /// `removeHandleFromMulti($id, $handle)`. libcurl reports the progress
    /// of a running transfer once more, so this may call back.
    #[doc(hidden)]
    pub fn remove_handle_from_multi(&self, id: i64, handle: &CurlHandle) -> Throws<()> {
        self.state().exec_depth += 1;
        let result = self.multi_handle().and_then(|multi| {
            let code = curl_multi_remove_handle(&multi, handle);
            code.map(drop).map_err(from_thrown)
        });
        self.state().exec_depth -= 1;
        self.unmark_proxy_tunnel_active(id);
        self.finish_deferred_work().and(result)
    }

    /// Runs what was deferred, unless an outer call still uses the multi
    /// handle.
    pub(super) fn finish_deferred_work(&self) -> Throws<()> {
        {
            let mut state = self.state();
            if state.exec_depth > 0 || state.is_finishing {
                return Ok(());
            }
            state.is_finishing = true;
        }
        let result = self.run_deferred_work();
        self.state().is_finishing = false;
        result
    }

    fn run_deferred_work(&self) -> Throws<()> {
        // New requests only need libcurl to be idle
        self.flush_deferred_adds()?;
        if self.state().message_depth > 0 {
            return Ok(());
        }
        let mut failure = None;
        loop {
            // The callbacks of a removal may cancel, add or close
            self.cleanup_deferred_cancels(&mut failure);
            self.flush_deferred_adds()?;
            let state = self.state();
            let has_adds = state.phase == Phase::Open && !state.deferred_adds.is_empty();
            if state.deferred_cancels.is_empty() && !has_adds {
                break;
            }
        }
        let closed_by = self.state().deferred_close;
        if closed_by.is_some() {
            self.free_handles(&mut failure);
        }
        match failure {
            Some(failure) if closed_by != Some(Close::Destructor) => Err(failure),
            _ => Ok(()),
        }
    }

    /// Attaches the requests that were made in a callback.
    fn flush_deferred_adds(&self) -> Throws<()> {
        let adds = {
            let mut state = self.state();
            if state.phase != Phase::Open {
                return Ok(());
            }
            mem::take(&mut state.deferred_adds)
        };
        for (id, token) in adds {
            let entry = self.state().handles.get(&id).cloned();
            if let Some(entry) = entry.filter(|entry| entry.token == token) {
                self.attach_or_reject(id, &entry)?;
            }
        }
        Ok(())
    }

    /// Fails a `wait()` in a callback of libcurl, where the transfer
    /// cannot go on: why, as [`Self::describe_stalled_wait`].
    pub(super) fn fail_nested_wait(&self, id: i64, token: Token) -> Throws<&'static str> {
        let stalled = self.describe_stalled_wait(id, token);
        if !self.has_request(id, token) {
            return Ok(stalled);
        }
        let Some(entry) = self.take_request(id) else {
            return Ok(stalled);
        };
        let message = "Cannot synchronously wait for a transfer from inside a cURL callback on \
                       the same cURL multi handler; the callback must return before the transfer \
                       can progress.";
        let failure = failure(&entry.easy, message, None);
        if entry.attached {
            self.defer_cancel(id, &entry);
        } else {
            let _ = dispose(&entry.easy);
        }
        entry.deferred.reject(failure)?;
        Ok(stalled)
    }

    /// Takes out the attached transfers, whose callbacks PHP skipped while
    /// an exception was on its way.
    pub(super) fn cancel_interrupted_transfers(&self) -> Vec<Entry> {
        let entries: Vec<_> = self
            .state()
            .handles
            .iter()
            .filter(|(_, entry)| entry.attached)
            .map(|(id, entry)| (*id, entry.clone()))
            .collect();
        for (id, entry) in &entries {
            let removed = self.state().handles.shift_remove(id);
            drop(removed);
            self.defer_cancel(*id, entry);
        }
        entries.into_iter().map(|(_, entry)| entry).collect()
    }

    /// `cancel($id, $waitToken)`; nothing for a request that has ended.
    pub(super) fn cancel(&self, id: i64, token: Token) -> Throws<()> {
        if !self.has_request(id, token) {
            return Ok(());
        }
        let Some(entry) = self.take_request(id) else {
            return Ok(());
        };
        if self.state().exec_depth > 0 {
            self.defer_cancel(id, &entry);
            return Ok(());
        }
        let mut failure = None;
        if entry.attached {
            capture(&mut failure, self.remove_easy(id, &entry.easy));
        }
        capture(&mut failure, dispose(&entry.easy));
        failure.map_or(Ok(()), Err)
    }

    fn cleanup_deferred_cancels(&self, failure: &mut Option<Value>) {
        let cancels = mem::take(&mut self.state().deferred_cancels);
        for (id, cancel) in cancels {
            if cancel.attached {
                capture(failure, self.remove_easy(id, &cancel.easy));
            }
            capture(failure, dispose(&cancel.easy));
        }
    }
}

/// `close()` rejects a pending promise; a destructor does not.
fn reject_closed(entry: &Entry, by: Close, failure: &mut Option<Value>) {
    if by == Close::Explicit && is_pending(&*entry.deferred) {
        capture(failure, entry.deferred.reject(handler_closed(&entry.easy)));
    }
}
