//! What the response body streams share: the methods they take from
//! `StreamDecoratorTrait` unchanged, and the metadata of a failed body.
//!
//! Upstream: none

use php2rs_compatibility_tools::value::{Key, Value};
use psr_http_message::Stream as PsrStream;

/// `getMetadata($key)` of a body that may have failed: it has not timed
/// out, whatever a stale flag on the transport says, so callers report the
/// failure itself.
pub(super) fn metadata_after_failure(
    stream: &PsrStream,
    key: Option<&[u8]>,
    failed: bool,
) -> Value {
    if failed && key == Some(b"timed_out") {
        return Value::Bool(false);
    }
    let mut metadata = stream.get_metadata(key);
    if failed
        && key.is_none()
        && let Value::Array(metadata) = &mut metadata
    {
        metadata.insert(Key::from("timed_out"), Value::Bool(false));
    }
    metadata
}

/// Implements methods of `StreamInterface` with the `decorated_*` methods
/// of `StreamDecoratorTrait`, as a PHP class takes the methods of the trait
/// it does not declare.
macro_rules! decorated {
    (@ to_php_string) => {
        fn to_php_string(&self) -> Result<PhpString, Thrown> {
            self.decorated_to_string()
        }
    };
    (@ close) => {
        fn close(&self) -> Result<(), Thrown> {
            self.decorated_close()
        }
    };
    (@ detach) => {
        fn detach(&self) -> Option<Resource> {
            self.decorated_detach()
        }
    };
    (@ detach_clone) => {
        fn detach_clone(&self) -> Result<Option<Resource>, Thrown> {
            self.decorated_detach_clone()
        }
    };
    (@ get_size) => {
        fn get_size(&self) -> Result<Option<i64>, Thrown> {
            self.decorated_get_size()
        }
    };
    (@ tell) => {
        fn tell(&self) -> Result<i64, Thrown> {
            self.decorated_tell()
        }
    };
    (@ eof) => {
        fn eof(&self) -> bool {
            self.decorated_eof()
        }
    };
    (@ is_seekable) => {
        fn is_seekable(&self) -> bool {
            self.decorated_is_seekable()
        }
    };
    (@ seek) => {
        fn seek(&self, offset: i64, whence: Whence) -> Result<(), Thrown> {
            self.decorated_seek(offset, whence)
        }
    };
    (@ is_writable) => {
        fn is_writable(&self) -> bool {
            self.decorated_is_writable()
        }
    };
    (@ write) => {
        fn write(&self, string: &[u8]) -> Result<i64, Thrown> {
            self.decorated_write(string)
        }
    };
    (@ is_readable) => {
        fn is_readable(&self) -> bool {
            self.decorated_is_readable()
        }
    };
    (@ get_contents) => {
        fn get_contents(&self) -> Result<PhpString, Thrown> {
            self.decorated_get_contents()
        }
    };
    (@ get_metadata) => {
        fn get_metadata(&self, key: Option<&[u8]>) -> Value {
            self.decorated_get_metadata(key)
        }
    };
    ($($method:ident),+ $(,)?) => {
        $(decorated!(@ $method);)+
    };
}

pub(super) use decorated;
