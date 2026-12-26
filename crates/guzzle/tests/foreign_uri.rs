//! A URI class of another package.
//!
//! Upstream: none

use std::sync::Arc;

use php2rs_compatibility_tools::value::{PhpString, Thrown};
use psr_http_message::{Uri as PsrUri, UriInterface};

/// A `UriInterface` that is no `GuzzleHttp\Psr7\Uri`: what upstream
/// mocks, and its `UnvalidatedUri`. The string is fixed.
#[derive(Clone, Default)]
pub struct ForeignUri {
    pub string: PhpString,
    pub scheme: PhpString,
    pub host: PhpString,
    pub port: Option<i64>,
    pub path: PhpString,
}

impl UriInterface for ForeignUri {
    fn get_scheme(&self) -> PhpString {
        self.scheme.clone()
    }

    fn get_authority(&self) -> PhpString {
        PhpString::default()
    }

    fn get_user_info(&self) -> PhpString {
        PhpString::default()
    }

    fn get_host(&self) -> PhpString {
        self.host.clone()
    }

    fn get_port(&self) -> Option<i64> {
        self.port
    }

    fn get_path(&self) -> PhpString {
        self.path.clone()
    }

    fn get_query(&self) -> PhpString {
        PhpString::default()
    }

    fn get_fragment(&self) -> PhpString {
        PhpString::default()
    }

    fn with_scheme(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_user_info(&self, _: &[u8], _: Option<&[u8]>) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_host(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_port(&self, _: Option<i64>) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_path(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_query(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_fragment(&self, _: &[u8]) -> PsrUri {
        Arc::new(self.clone())
    }

    fn to_php_string(&self) -> PhpString {
        self.string.clone()
    }
}
