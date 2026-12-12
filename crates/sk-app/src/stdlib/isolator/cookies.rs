use super::*;
use crate::embed::{isolate_cookies, HostCookie, IsolateCookies, SameSite};
use redjs::webapi::cookies::Cookie;
use std::time::UNIX_EPOCH;

fn brand() -> redjs::capi::JSClassRef {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS.get_or_init(|| unsafe { make_host_class::<IsolateCookies>("IsolateCookies") as usize })
        as _
}

unsafe fn receiver(g: G, args: &HostArgs) -> Js<IsolateCookies> {
    unsafe {
        match host_data::<IsolateCookies>(g, brand(), args.this().0) {
            Some(jar) => Ok(jar.clone()),
            None => type_error(g, "Call this method on an isolate cookie store"),
        }
    }
}

unsafe fn url_arg(g: G, v: u64) -> Js<String> {
    unsafe {
        let s = string(g, v, "Cookie URL")?;
        if url::Url::parse(&s).is_ok_and(|url| {
            url.has_host() && matches!(url.scheme(), "http" | "https" | "ws" | "wss")
        }) {
            Ok(s)
        } else {
            type_error(g, "Use an absolute HTTP(S) or WebSocket URL for cookies")
        }
    }
}

unsafe fn record(g: G, cookie: &Cookie) -> u64 {
    unsafe {
        let obj = new_object(g, UNDEF);
        for (k, v) in [
            ("name", js_string(g, &cookie.name)),
            ("value", js_string(g, &cookie.value)),
            ("domain", js_string(g, &cookie.domain)),
            ("path", js_string(g, &cookie.path)),
            ("hostOnly", enc_bool(cookie.host_only)),
            ("secure", enc_bool(cookie.secure)),
            ("httpOnly", enc_bool(cookie.http_only)),
            ("sameSite", js_string(g, cookie.same_site.as_str())),
            (
                "expires",
                cookie.expires.map_or(NULL, |t| enc_f64(t as f64 * 1000.)),
            ),
        ] {
            define(g, obj, k, v, 0);
        }
        obj
    }
}

std_fn!(pub(super) fn open(g, args) {
    let key = string(g, args.arg(0).0, "cookieStore")?;
    match isolate_cookies(&key) {
        Ok(jar) => Ok(host_create(g, brand(), prototype(g, "IsolateCookies"), jar)),
        Err(why) => type_error(g, &why),
    }
});

std_fn!(fn get_cookie(g, args) {
    let jar = receiver(g, &args)?;
    let url = url_arg(g, args.arg(0).0)?;
    let name = string(g, args.arg(1).0, "Cookie name")?;
    Ok(jar
        .records(&url)
        .iter()
        .find(|c| c.name == name)
        .map_or(NULL, |c| record(g, c)))
});

std_fn!(fn get_all(g, args) {
    let jar = receiver(g, &args)?;
    let url = url_arg(g, args.arg(0).0)?;
    let arr = new_array(g);
    for (i, cookie) in jar.records(&url).iter().enumerate() {
        set_i(g, arr, i as u32, record(g, cookie));
    }
    Ok(arr)
});

std_fn!(fn set_cookie(g, args) {
    let jar = receiver(g, &args)?;
    let bag = args.arg(0).0;
    let field = |key| try_option(g, bag, key);
    let optional = |key| match field(key)? {
        UNDEF => Ok(None),
        v => string(g, v, key).map(Some),
    };
    let flag = |key| match field(key)? {
        TRUE => Ok(true),
        FALSE | UNDEF => Ok(false),
        _ => type_error(g, &format!("{key} must be a boolean")),
    };
    let cookie = HostCookie {
        url: url_arg(g, field("url")?)?,
        name: string(g, field("name")?, "Cookie name")?,
        value: string(g, field("value")?, "Cookie value")?,
        domain: optional("domain")?,
        path: optional("path")?,
        secure: flag("secure")?,
        http_only: flag("httpOnly")?,
        same_site: match choice(
            g,
            field("sameSite")?,
            &["", "None", "Lax", "Strict"],
            0,
            "sameSite",
        )? {
            1 => SameSite::None,
            2 => SameSite::Lax,
            3 => SameSite::Strict,
            _ => SameSite::Unspecified,
        },
        expires: match field("expires")? {
            UNDEF | NULL => None,
            v => {
                let ms = count(g, v, "expires")?;
                let Some(t) = UNIX_EPOCH.checked_add(Duration::from_millis(ms as u64)) else {
                    return range_error(
                        g,
                        "Use a valid Unix timestamp in milliseconds for expires",
                    );
                };
                Some(t)
            }
        },
    };
    match jar.set(cookie) {
        Ok(()) => Ok(UNDEF),
        Err(why) => type_error(g, &why),
    }
});

std_fn!(fn delete(g, args) {
    let jar = receiver(g, &args)?;
    let url = url_arg(g, args.arg(0).0)?;
    let name = string(g, args.arg(1).0, "Cookie name")?;
    Ok(enc_f64(jar.remove(&url, &name) as f64))
});

std_fn!(fn clear(g, args) {
    receiver(g, &args)?.clear();
    Ok(UNDEF)
});

pub(super) unsafe fn install(g: G) -> u64 {
    unsafe {
        class(
            g,
            &ClassSpec {
                name: "IsolateCookies",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[
                    ("get", 2, get_cookie),
                    ("getAll", 1, get_all),
                    ("set", 1, set_cookie),
                    ("delete", 2, delete),
                    ("clear", 0, clear),
                ],
                getters: &[],
                accessors: &[],
            },
        )
        .ctor
    }
}
