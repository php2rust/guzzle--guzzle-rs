//! The `assert…OptionTypes()` methods of Client.php: the types of the
//! request options.
//!
//! Upstream: guzzlehttp/guzzle src/Client.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::diagnostic_value::escape;
use guzzle_psr7::utils::stream_from_value;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};

use crate::cookie::as_cookie_jar;
use crate::exception::invalid_argument;
use crate::php::{get, is_callable};

const PART_TYPE: &str = "array{name: string|int, contents: mixed, headers?: array<array-key, string>, filename?: string}";

/// `invalidRequestOptionType($option, $expected, $value)`.
fn invalid_type(option: &[u8], expected: &str, value: &Value) -> Value {
    invalid_argument(
        PhpString::from(
            [
                b"Passing ".as_slice(),
                value.debug_type().as_bytes(),
                b" to request option \"",
                escape(option).as_ref(),
                b"\" is invalid; expected ",
                expected.as_bytes(),
                b".",
            ]
            .concat(),
        ),
        0,
        None,
    )
}

fn check(valid: bool, option: &[u8], expected: &str, value: &Value) -> Throws<()> {
    if valid {
        Ok(())
    } else {
        Err(invalid_type(option, expected, value))
    }
}

/// `$path.'.'.$key`.
fn join(path: &[u8], key: &Key) -> Vec<u8> {
    [path, b".", &key.bytes()].concat()
}

const fn is_string(value: &Value) -> bool {
    matches!(value, Value::String(_))
}

const fn is_bool(value: &Value) -> bool {
    matches!(value, Value::Bool(_))
}

const fn is_int(value: &Value) -> bool {
    matches!(value, Value::Int(_))
}

const fn is_number(value: &Value) -> bool {
    matches!(value, Value::Int(_) | Value::Float(_))
}

const fn is_string_or_null(value: &Value) -> bool {
    matches!(value, Value::String(_) | Value::Null)
}

fn is_finite_non_negative(value: &Value) -> bool {
    match value {
        Value::Int(i) => *i >= 0,
        Value::Float(f) => f.is_finite() && *f >= 0.0,
        _ => false,
    }
}

/// An `assertIfPresentAndNot…()`: the option, what is valid, and the
/// expected type of the message.
type Rule = (&'static str, fn(&Value) -> bool, &'static str);

fn assert_rules(options: &PhpArray, prefix: &str, rules: &[Rule]) -> Throws<()> {
    for (option, is_valid, expected) in rules {
        if let Some(value) = get(options, option) {
            let path = format!("{prefix}{option}");
            check(is_valid(value), path.as_bytes(), expected, value)?;
        }
    }
    Ok(())
}

/// `assertRequestOptionTypes($options)`. The caller has removed the null
/// options. The checks run in upstream's order: the first failure is the
/// one reported.
pub fn assert_request_option_types(options: &PhpArray) -> Throws<()> {
    if let Some(allow_redirects) = get(options, "allow_redirects") {
        check(
            matches!(allow_redirects, Value::Bool(_) | Value::Array(_)),
            b"allow_redirects",
            "bool|array",
            allow_redirects,
        )?;
        if let Value::Array(settings) = allow_redirects {
            assert_allow_redirects(settings)?;
        }
    }
    if let Some(auth) = get(options, "auth") {
        assert_auth(auth)?;
    }
    assert_tls_file(options, "cert")?;
    assert_rules(
        options,
        "",
        &[
            ("cert_type", is_string, "string"),
            ("connect_timeout", is_number, "int|float"),
            (
                "crypto_groups",
                |v| matches!(v, Value::Array(_)),
                "non-empty-array<array-key, string>",
            ),
            ("crypto_method", is_int, "int"),
            ("crypto_method_max", is_int, "int"),
            (
                "debug",
                |v| matches!(v, Value::Bool(_) | Value::Resource(_)),
                "bool|resource",
            ),
            (
                "decode_content",
                |v| matches!(v, Value::Bool(_) | Value::String(_)),
                "bool|string",
            ),
            (
                "delay",
                is_finite_non_negative,
                "finite int|float greater than or equal to 0",
            ),
            (
                "expect",
                |v| matches!(v, Value::Bool(_) | Value::Int(_)),
                "bool|int",
            ),
        ],
    )?;
    if let Some(form_params) = get(options, "form_params") {
        let Value::Array(values) = form_params else {
            return Err(invalid_type(
                b"form_params",
                "array<array-key, string|int|float|bool|null|array>",
                form_params,
            ));
        };
        assert_form_params(values, b"form_params")?;
        assert_finite_floats(values, b"form_params")?;
    }
    assert_rules(
        options,
        "",
        &[(
            "force_ip_resolve",
            |v| matches!(v, Value::String(s) if matches!(s.as_bytes(), b"v4" | b"v6")),
            "\"v4\"|\"v6\"",
        )],
    )?;
    if let Some(headers) = get(options, "headers") {
        assert_header_option_types(headers)?;
    }
    assert_rules(options, "", &[("http_errors", is_bool, "bool")])?;
    assert_options_from_multipart(options)
}

/// The checks of `assertRequestOptionTypes()` from `multipart` on.
fn assert_options_from_multipart(options: &PhpArray) -> Throws<()> {
    if let Some(multipart) = get(options, "multipart") {
        assert_multipart(multipart)?;
    }
    assert_multiplex(options)?;
    assert_rules(
        options,
        "",
        &[
            ("on_headers", is_callable, "callable"),
            ("on_stats", is_callable, "callable"),
            ("on_trailers", is_callable, "callable"),
            ("progress", is_callable, "callable"),
        ],
    )?;
    assert_protocols(options, b"protocols")?;
    assert_proxy(options)?;
    assert_rules(
        options,
        "",
        &[(
            "proxy_tls",
            |v| matches!(v, Value::Array(_)),
            "array{verify?: bool|string}",
        )],
    )?;
    if let Some(Value::Array(proxy_tls)) = get(options, "proxy_tls") {
        assert_rules(
            proxy_tls,
            "proxy_tls.",
            &[(
                "verify",
                |v| matches!(v, Value::Bool(_) | Value::String(_)),
                "bool|string",
            )],
        )?;
    }
    assert_rules(
        options,
        "",
        &[
            ("read_timeout", is_number, "int|float"),
            ("retries", is_int, "int"),
            (
                "sink",
                |v| {
                    matches!(v, Value::Resource(_) | Value::String(_))
                        || stream_from_value(v).is_some()
                },
                "resource|string|StreamInterface",
            ),
        ],
    )?;
    assert_tls_file(options, "ssl_key")?;
    assert_rules(
        options,
        "",
        &[
            ("ssl_key_type", is_string, "string"),
            ("stream", is_bool, "bool"),
            (
                "stream_context",
                |v| matches!(v, Value::Array(_)),
                "array<array-key, mixed>",
            ),
            ("synchronous", is_bool, "bool"),
            ("timeout", is_number, "int|float"),
            (
                "verify",
                |v| matches!(v, Value::Bool(_) | Value::String(_)),
                "bool|string",
            ),
            (
                "version",
                |v| is_string(v) || is_number(v),
                "string|int|float",
            ),
            (
                "curl",
                |v| matches!(v, Value::Array(_)),
                "array<int|string, mixed>",
            ),
            (
                "cookies",
                |v| matches!(v, Value::Bool(false)) || as_cookie_jar(v).is_some(),
                "false|CookieJarInterface",
            ),
        ],
    )
}

fn assert_allow_redirects(settings: &PhpArray) -> Throws<()> {
    let prefix = "allow_redirects.";
    assert_rules(
        settings,
        prefix,
        &[
            ("max", is_int, "int"),
            ("strict", is_bool, "bool"),
            ("referer", is_bool, "bool"),
        ],
    )?;
    assert_protocols(settings, b"allow_redirects.protocols")?;
    assert_rules(
        settings,
        prefix,
        &[
            ("on_redirect", is_callable, "callable"),
            ("track_redirects", is_bool, "bool"),
        ],
    )
}

fn assert_auth(auth: &Value) -> Throws<()> {
    let auth = match auth {
        Value::Bool(false) | Value::String(_) => return Ok(()),
        Value::Array(auth) if auth.is_empty() => return Ok(()),
        Value::Array(auth) => auth,
        other => {
            return Err(invalid_type(
                b"auth",
                "array{0: string, 1: string, 2?: string|null}|string|false|null",
                other,
            ));
        }
    };
    let item = |index| auth.get(&Key::Int(index)).unwrap_or(&Value::Null);
    check(is_string(item(0)), b"auth.0", "string", item(0))?;
    check(is_string(item(1)), b"auth.1", "string", item(1))?;
    check(
        is_string_or_null(item(2)),
        b"auth.2",
        "string|null",
        item(2),
    )
}

fn assert_form_params(values: &PhpArray, path: &[u8]) -> Throws<()> {
    for (key, item) in values.iter() {
        let path = join(path, key);
        match item {
            Value::Array(values) => assert_form_params(values, &path)?,
            Value::Object(_) | Value::Resource(_) => {
                return Err(invalid_type(
                    &path,
                    "string|int|float|bool|null|array",
                    item,
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// `assertFiniteFloats($values, $option)`.
pub fn assert_finite_floats(values: &PhpArray, option: &[u8]) -> Throws<()> {
    for (key, value) in values.iter() {
        let path = join(option, key);
        match value {
            Value::Array(values) => assert_finite_floats(values, &path)?,
            Value::Float(f) if !f.is_finite() => {
                let message = [
                    b"Passing a non-finite float to request option \"".as_slice(),
                    escape(&path).as_ref(),
                    b"\" is invalid; non-finite floats are not supported.",
                ]
                .concat();
                return Err(invalid_argument(PhpString::from(message), 0, None));
            }
            _ => {}
        }
    }
    Ok(())
}

/// `assertHeaderOptionTypes($headers)`: the headers as an array.
pub fn assert_header_option_types(headers: &Value) -> Throws<&PhpArray> {
    const VALUE_TYPE: &str = "string|non-empty-array<array-key, string>";
    let Value::Array(array) = headers else {
        return Err(invalid_type(
            b"headers",
            "array<array-key, string|non-empty-array<array-key, string>>|null",
            headers,
        ));
    };
    for (name, value) in array.iter() {
        let path = join(b"headers", name);
        match value {
            Value::Array(values) if !values.is_empty() => {
                for (index, item) in values.iter() {
                    check(is_string(item), &join(&path, index), "string", item)?;
                }
            }
            _ => check(is_string(value), &path, VALUE_TYPE, value)?,
        }
    }
    Ok(array)
}

fn assert_multipart(multipart: &Value) -> Throws<()> {
    let Value::Array(parts) = multipart else {
        return Err(invalid_type(
            b"multipart",
            &format!("array<array-key, {PART_TYPE}>"),
            multipart,
        ));
    };
    for (index, part) in parts.iter() {
        let path = join(b"multipart", index);
        let Value::Array(fields) = part else {
            return Err(invalid_type(&path, PART_TYPE, part));
        };
        let field = |name: &str| [path.as_slice(), b".", name.as_bytes()].concat();
        let name = get(fields, "name").unwrap_or(&Value::Null);
        check(
            is_string(name) || is_int(name),
            &field("name"),
            "string|int",
            name,
        )?;
        check(get(fields, "contents").is_some(), &path, PART_TYPE, part)?;
        if let Some(headers) = get(fields, "headers") {
            let Value::Array(array) = headers else {
                return Err(invalid_type(
                    &field("headers"),
                    "array<array-key, string>",
                    headers,
                ));
            };
            for (name, value) in array.iter() {
                check(
                    is_string(value),
                    &join(&field("headers"), name),
                    "string",
                    value,
                )?;
            }
        }
        if let Some(filename) = get(fields, "filename") {
            check(is_string(filename), &field("filename"), "string", filename)?;
        }
    }
    Ok(())
}

fn assert_multiplex(options: &PhpArray) -> Throws<()> {
    match get(options, "multiplex") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(mode))
            if matches!(
                mode.as_bytes(),
                b"none" | b"eager" | b"wait" | b"require_eager" | b"require_wait"
            ) =>
        {
            Ok(())
        }
        Some(other) => Err(invalid_argument(
            format!(
                "The \"multiplex\" option must be null or a GuzzleHttp\\Multiplexing::* constant; received {}.",
                other.debug_type()
            ),
            0,
            None,
        )),
    }
}

/// `assertIfPresentAndNotProtocolArray()` of the `protocols` option.
fn assert_protocols(options: &PhpArray, path: &[u8]) -> Throws<()> {
    let Some(protocols) = get(options, "protocols") else {
        return Ok(());
    };
    let array = match protocols {
        Value::Array(array) if !array.is_empty() => array,
        other => {
            return Err(invalid_type(
                path,
                "non-empty-array<array-key, \"http\"|\"https\">",
                other,
            ));
        }
    };
    for (index, protocol) in array.iter() {
        let path = join(path, index);
        check(is_string(protocol), &path, "string", protocol)?;
        check(
            matches!(protocol, Value::String(p) if matches!(p.as_bytes(), b"http" | b"https")),
            &path,
            "\"http\"|\"https\"",
            protocol,
        )?;
    }
    Ok(())
}

fn assert_proxy(options: &PhpArray) -> Throws<()> {
    let Some(proxy) = get(options, "proxy") else {
        return Ok(());
    };
    let Value::Array(proxies) = proxy else {
        return check(
            is_string(proxy),
            b"proxy",
            "string|array{http?: string|null, https?: string|null, no?: string|array<array-key, string>|null}",
            proxy,
        );
    };
    assert_rules(
        proxies,
        "proxy.",
        &[
            ("http", is_string_or_null, "string|null"),
            ("https", is_string_or_null, "string|null"),
        ],
    )?;
    let no_proxy = get(proxies, "no").unwrap_or(&Value::Null);
    let Value::Array(areas) = no_proxy else {
        return check(
            is_string_or_null(no_proxy),
            b"proxy.no",
            "string|array<array-key, string>|null",
            no_proxy,
        );
    };
    for (index, area) in areas.iter() {
        check(is_string(area), &join(b"proxy.no", index), "string", area)?;
    }
    Ok(())
}

/// `assertTlsFileOptionTypes($options, $option)`.
fn assert_tls_file(options: &PhpArray, option: &str) -> Throws<()> {
    let Some(value) = get(options, option) else {
        return Ok(());
    };
    let Value::Array(file) = value else {
        return check(
            is_string(value),
            option.as_bytes(),
            "string|array{0: string, 1?: string}",
            value,
        );
    };
    let item = |index| file.get(&Key::Int(index)).unwrap_or(&Value::Null);
    check(
        is_string(item(0)),
        format!("{option}.0").as_bytes(),
        "string",
        item(0),
    )?;
    check(
        is_string_or_null(item(1)),
        format!("{option}.1").as_bytes(),
        "string|null",
        item(1),
    )
}
