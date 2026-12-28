//! Port of Pool.php: sends many requests with a limit on how many run at
//! once.
//!
//! An exception that a function of the list throws reaches the promise as
//! a copy with its class, message, code and previous exception: PHP
//! iterators cannot carry the object itself in php-value.
//!
//! Upstream: guzzlehttp/guzzle src/Pool.php

use std::slice;
use std::sync::{Arc, Mutex};

use guzzle_promises::create::{Iter, iter_for};
use guzzle_promises::each_promise::{Concurrency, Config, EachFn, EachPromise, each_fn};
use guzzle_promises::exception::Throws;
use guzzle_promises::{PromiseRef, PromisorInterface};
use php2rs_compatibility_tools::value::iteration::Generator;
use php2rs_compatibility_tools::value::numeric::int_cast;
use php2rs_compatibility_tools::value::{Key, PhpArray, Thrown, Value};

use crate::Client;
use crate::php::{self, as_request, callable, error, get, is_callable, isset, to_thrown};

/// The `concurrency` of a pool that does not set it.
const DEFAULT_CONCURRENCY: i64 = 25;

/// `GuzzleHttp\Pool`.
#[derive(Debug)]
pub struct Pool {
    each: EachPromise,
}

impl Pool {
    /// `GuzzleHttp\Pool`.
    pub const CLASS: &'static str = "GuzzleHttp\\Pool";

    /// `new Pool($client, $requests, $config)`.
    ///
    /// `requests` is an array, a generator or another iterable of requests
    /// and of callables that get the request options and return a response
    /// or a promise. The config holds `concurrency` (a number, or a
    /// callable that gets the number of pending requests), `options` (the
    /// request options) and the callbacks `fulfilled` and `rejected`,
    /// which get the result, its key and the aggregate promise. Observer
    /// callbacks of the options also get the key of the request.
    pub fn new(client: &Client, requests: &Value, config: &PhpArray) -> Throws<Self> {
        Self::with_order(client, requests, config, None)
    }

    /// [`Self::new()`], which also adds the key of each request to `order`
    /// when it reads the request.
    fn with_order(
        client: &Client,
        requests: &Value,
        config: &PhpArray,
        order: Option<Results>,
    ) -> Throws<Self> {
        let options = match get(config, "options") {
            None | Some(Value::Null) => PhpArray::new(),
            Some(Value::Array(options)) => options.clone(),
            Some(other) => {
                return Err(error(
                    "TypeError",
                    format!(
                        "GuzzleHttp\\Pool::keyedRequestOptions(): Argument #1 ($options) must be of type array, {} given",
                        other.debug_type()
                    ),
                ));
            }
        };
        let sender = Sender {
            client: client.clone(),
            requests: iter_for(requests)?,
            options,
            started: false,
            order,
        };
        let config = Config {
            concurrency: Some(concurrency(get(config, "concurrency"))),
            fulfilled: observer(config, "fulfilled"),
            rejected: observer(config, "rejected"),
        };
        Ok(Self {
            each: EachPromise::from_iter(Box::new(Generator::new(sender)), config),
        })
    }

    /// `Pool::batch($client, $requests, $options)`: sends the requests and
    /// returns the responses and exceptions, with the keys and in the order
    /// of the requests.
    pub fn batch(client: &Client, requests: &Value, options: &PhpArray) -> Throws<PhpArray> {
        let results = Results::default();
        let mut options = options.clone();
        for name in ["fulfilled", "rejected"] {
            let callback = isset(&options, name)
                .then(|| get(&options, name).cloned())
                .flatten();
            let results = Results::clone(&results);
            let collect = callable(move |arguments| {
                let [value, key, ..] = arguments else {
                    return Ok(Value::Null);
                };
                if let Some(callback) = &callback {
                    php::call(callback, &[value.clone(), key.clone()])?;
                }
                if let Some(key) = Key::from_value(key) {
                    php::lock(&results).insert(key, value.clone());
                }
                Ok(Value::Null)
            });
            options.insert(name, collect);
        }
        let order = Results::default();
        Self::with_order(client, requests, &options, Some(Results::clone(&order)))?
            .promise()
            .wait(true)?;
        // array_replace($order, $res)
        let mut ordered = php::lock(&order).clone();
        for (key, result) in php::lock(&results).iter() {
            ordered.insert(key.clone(), result.clone());
        }
        Ok(ordered)
    }
}

impl PromisorInterface for Pool {
    fn promise(&self) -> PromiseRef {
        self.each.promise()
    }
}

/// The results that the callbacks of [`Pool::batch`] collect, and the order
/// of its requests.
#[expect(
    clippy::disallowed_types,
    reason = "both callbacks write to the results, as by reference in PHP"
)]
type Results = Arc<Mutex<PhpArray>>;

/// The body of the generator that sends the requests one by one.
struct Sender {
    client: Client,
    requests: Iter,
    options: PhpArray,
    started: bool,
    /// `$order` of [`Pool::batch`]: the keys of the requests so far.
    order: Option<Results>,
}

impl Sender {
    /// Sends the next request: its key and the promise.
    fn advance(&mut self) -> Result<Option<(Value, Value)>, Thrown> {
        if self.started {
            self.requests.next()?;
        } else {
            self.started = true;
            self.requests.rewind()?;
        }
        if !self.requests.valid()? {
            return Ok(None);
        }
        let request = self.requests.current()?;
        let key = self.requests.key()?;
        if let (Some(order), Some(key)) = (&self.order, Key::from_value(&key)) {
            php::lock(order).insert(key, Value::Null);
        }
        let promise = self.send(&request, &key).map_err(|e| to_thrown(&e))?;
        Ok(Some((key, promise)))
    }

    fn send(&self, request: &Value, key: &Value) -> Throws<Value> {
        let options = keyed_request_options(self.options.clone(), key);
        if let Some(request) = as_request(request) {
            return Ok(self.client.send_async(request, options)?.to_value());
        }
        if is_callable(request) {
            return php::call(request, &[Value::Array(options)]);
        }
        Err(error(
            "InvalidArgumentException",
            "Each value yielded by the iterator must be a Psr\\Http\\Message\\RequestInterface or a callable that returns a promise that fulfills with a Psr\\Http\\Message\\ResponseInterface object.",
        ))
    }
}

impl Iterator for Sender {
    type Item = Result<(Value, Value), Thrown>;

    fn next(&mut self) -> Option<Self::Item> {
        self.advance().transpose()
    }
}

/// The `concurrency` option of `EachPromise`.
fn concurrency(option: Option<&Value>) -> Concurrency {
    match option {
        None | Some(Value::Null) => Concurrency::Limit(DEFAULT_CONCURRENCY),
        Some(limit) if is_callable(limit) => {
            let limit = limit.clone();
            Concurrency::dynamic(move |pending| {
                let pending = i64::try_from(pending).unwrap_or(i64::MAX);
                php::call(&limit, &[Value::Int(pending)]).map(|limit| int_cast(&limit))
            })
        }
        Some(limit) => Concurrency::Limit(int_cast(limit)),
    }
}

/// The `fulfilled` or `rejected` callback of `EachPromise`.
fn observer(config: &PhpArray, name: &str) -> Option<EachFn> {
    let callback = get(config, name).filter(|callback| !matches!(callback, Value::Null))?;
    let callback = callback.clone();
    Some(each_fn(move |result, key, aggregate| {
        php::call(&callback, &[result, key, aggregate.to_value()]).map(drop)
    }))
}

/// `keyedRequestOptions($options, $key)`: the observer callbacks also get
/// the key of the request.
fn keyed_request_options(mut options: PhpArray, key: &Value) -> PhpArray {
    if let Some(Value::Array(redirects)) = options.get_mut(&Key::from("allow_redirects")) {
        add_key(redirects, "on_redirect", 3, key);
    }
    add_key(&mut options, "on_headers", 2, key);
    add_key(&mut options, "on_stats", 1, key);
    add_key(&mut options, "on_trailers", 3, key);
    add_key(&mut options, "progress", 4, key);
    options
}

/// Wraps the callable `$options[$name]`, if it is one: the key follows its
/// first `arity` arguments. Only `progress` returns a result.
fn add_key(options: &mut PhpArray, name: &str, arity: usize, key: &Value) {
    let Some(callback) = get(options, name).filter(|callback| is_callable(callback)) else {
        return;
    };
    let (callback, key) = (callback.clone(), key.clone());
    let returns = name == "progress";
    let keyed = callable(move |arguments| {
        let arguments = &arguments[..arity.min(arguments.len())];
        let result = php::call(&callback, &[arguments, slice::from_ref(&key)].concat())?;
        Ok(if returns { result } else { Value::Null })
    });
    options.insert(name, keyed);
}
