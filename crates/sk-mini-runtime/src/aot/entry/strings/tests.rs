use crate::aot::{
    entry::{
        tests::{compile, fixture},
        Instance,
    },
    Image, Value,
};

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn dynamic_empty_strings_compare_and_branch_like_literals() {
    fixture(
        r#"(source: string) {
            const lines: string[] = [];
            for (const raw of source.split("\n")) {
                const text = (raw.split(";")[0] ?? "").trim();
                if (!text) continue;
                lines.push(text);
            }
            return lines.join("|") === "one|two" && source.slice(1, 1) === ""
                && !source.repeat(0) && !Boolean(source.replace(/[\s\S]/g, ""));
        }"#,
        |m, f| {
            let source = m.string("\n; comment\n  \none ; text\ntwo\n").unwrap();
            m.collect(true);
            // SAFETY: the synchronous fixture borrows the rooted input string.
            let result = unsafe { m.call(f, &[source]) }.unwrap();
            assert_eq!(result.as_bool(), Some(true));
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn match_step_returns_null_at_exhaustion() {
    fixture(r#"(s:string){return s.matchAll(/a/g);}"#, |m, f| {
        let text = m.string("aba").unwrap();
        // SAFETY: the fixture creates the iterator in the active instance.
        let iter = unsafe { m.call(f, &[text]) }.unwrap();
        m.collect(true);
        // SAFETY: m stays pinned through all iterator operations.
        unsafe { m.context() };
        crate::aot::entry::callbacks::with_frame(&mut m.vm, |c| {
            for expected in [Some(0), Some(2), None, None] {
                // SAFETY: iter roots the regular expression and string.
                let result =
                    unsafe { c.run_native(|p| super::step_match(p.cast(), iter.bits).value) }?;
                if let Some(index) = expected {
                    let key = c.layout.intern(&c.image, "index")?;
                    assert_eq!(
                        crate::aot::entry::objects::get(c, result, key)?,
                        Some(redjs::webapi::util::enc_i32(index))
                    );
                } else {
                    assert_eq!(result, redjs::webapi::util::NULL);
                }
            }
            Ok(())
        })
        .unwrap()
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn string_legacy_methods_escape_quotes_and_preserve_units() {
    fixture(
        "(s:string,key:string,a:string){return s[key](a);}",
        |m, f| {
            for (method, expected) in [
                ("anchor", r#"<a name="&quot;i">🦀</a>"#),
                ("big", "<big>🦀</big>"),
                ("blink", "<blink>🦀</blink>"),
                ("bold", "<b>🦀</b>"),
                ("fixed", "<tt>🦀</tt>"),
                ("fontcolor", r#"<font color="&quot;i">🦀</font>"#),
                ("fontsize", r#"<font size="&quot;i">🦀</font>"#),
                ("italics", "<i>🦀</i>"),
                ("link", r#"<a href="&quot;i">🦀</a>"#),
                ("small", "<small>🦀</small>"),
                ("strike", "<strike>🦀</strike>"),
                ("sub", "<sub>🦀</sub>"),
                ("sup", "<sup>🦀</sup>"),
                ("concat", "🦀\"i"),
                ("toString", "🦀"),
                ("valueOf", "🦀"),
            ] {
                let args = [
                    m.string("🦀").unwrap(),
                    m.string(method).unwrap(),
                    m.string("\"i").unwrap(),
                ];
                // SAFETY: the string method receives rooted strings, and returns a fresh or borrowed string.
                let value = unsafe { m.call(f, &args) }.unwrap();
                m.collect(true);
                assert_eq!(m.text(&value).unwrap(), expected, "{method}");
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn string_indices_count_utf16_units_and_preserve_lone_surrogates() {
    fixture(
        "(s:string,k:string,a:unknown,b:unknown){return s[k](a,b);}",
        |m, f| {
            let s = m.string("x🦀x").unwrap();
            let mut call = |method: &str, a: Value, b: Value| {
                let key = m.string(method).unwrap();
                // SAFETY: the dynamic call uses the string prototype on a rooted string.
                unsafe { m.call(f, &[s.clone(), key, a, b]) }.unwrap()
            };
            let empty = Value::UNDEFINED;
            let one = Value::number(1.);
            let three = Value::number(3.);
            let cp = call("codePointAt", one.clone(), empty.clone());
            assert_eq!(cp.as_number(), Some(0x1f980 as f64));
            assert_eq!(
                call("codePointAt", Value::number(4.), empty.clone()).bits,
                empty.bits
            );
            assert_eq!(
                call("at", Value::number(-6.), empty.clone()).bits,
                empty.bits
            );
            let last = call("at", Value::number(-1.), empty.clone());
            let substring = call("substring", three, one);
            let substr = call("substr", Value::number(-3.), Value::number(2.));
            let high = call("at", Value::number(1.), empty.clone());
            let repeated = call("repeat", Value::number(2.7), empty);
            let units = m.string("x").unwrap();
            let index = m.string("lastIndexOf").unwrap();
            // SAFETY: the search and UTF-16 conversions read strings owned by the instance.
            unsafe {
                let at = m
                    .call(f, &[s, index, units, Value::number(f64::NAN)])
                    .unwrap();
                assert_eq!(at.as_number(), Some(3.));
                let key = m.string("isWellFormed").unwrap();
                assert_eq!(
                    m.call(f, &[high.clone(), key.clone()]).unwrap().as_bool(),
                    Some(false)
                );
                assert_eq!(
                    m.call(f, &[substr.clone(), key]).unwrap().as_bool(),
                    Some(true)
                );
                let key = m.string("toWellFormed").unwrap();
                let fixed = m.call(f, &[high, key]).unwrap();
                assert_eq!(m.text(&fixed).unwrap(), "�");
            }
            m.collect(true);
            assert_eq!(m.text(&last).unwrap(), "x");
            assert_eq!(m.text(&substring).unwrap(), "🦀");
            assert_eq!(m.text(&substr).unwrap(), "🦀");
            assert_eq!(m.text(&repeated).unwrap(), "x🦀xx🦀x");
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn image_string_literals_iterators_and_raw_templates() {
    let bytes = compile(
        r#"
        globalThis.raw = (s:string) => String.raw({raw: ["a\\n","/","."]},s,42);
        globalThis.repeat = (s:string) => s.repeat(2);
        globalThis.alias = (s:string) => s.trimLeft().trimRight();
        globalThis.iterator = (s:string) => {
            const i = s[Symbol.iterator]();
            return i.next().value+"-"+i.next().value;
        };
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: each function is synchronous and only accesses local strings and iterators.
    unsafe {
        m.evaluate(1).unwrap();
        for (name, input, expected) in [
            ("raw", "🦀", r"a\n🦀/42."),
            ("repeat", "🙂", "🙂🙂"),
            ("alias", "\u{feff}тест\n", "тест"),
            ("iterator", "🦀я", "🦀-я"),
        ] {
            let f = m.global(name).unwrap();
            let input = m.string(input).unwrap();
            let value = m
                .call(&f, &[input])
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            m.collect(true);
            assert_eq!(m.text(&value).unwrap(), expected, "{name}");
        }
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn string_unicode_normalization_case_and_localized_sorting() {
    fixture("(s:string, k:string, a:string){return s[k](a);}", |m, f| {
        for (method, input, arg, expected) in [
            ("normalize", "e\u{301}", "NFC", "é"),
            ("normalize", "é", "NFD", "e\u{301}"),
            ("normalize", "ﬀ", "NFKC", "ff"),
            ("normalize", "Ⅰ", "NFKD", "I"),
            ("toLocaleLowerCase", "İI", "tr", "iı"),
            ("toLocaleUpperCase", "iı", "tr", "İI"),
        ] {
            let args = [
                m.string(input).unwrap(),
                m.string(method).unwrap(),
                m.string(arg).unwrap(),
            ];
            // SAFETY: case mapping and normalization read string arguments only.
            let value = unsafe { m.call(f, &args) }.unwrap();
            m.collect(true);
            assert_eq!(m.text(&value).unwrap(), expected, "{method} {arg}");
        }
    });
    fixture("(s:string, b:string) {return s.localeCompare(b,'en',{numeric:true, sensitivity:'base',ignorePunctuation:true});}",|m,f|{
        for (a,b,order) in [("D-2","d10",-1.),("e","É",0.),("z9","a10",1.)]{
            let args=[m.string(a).unwrap(),m.string(b).unwrap()];
            // SAFETY: both operands and the collator options are owned by this invocation.
            let value=unsafe{m.call(f,&args)}.unwrap();
            assert_eq!(value.as_number(),Some(order));
        }
    });
}
