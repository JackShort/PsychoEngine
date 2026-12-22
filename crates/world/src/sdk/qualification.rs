//! A real step budget is exhausted after another handler already returned
//! effects. Compare all persistent state, including owner-scoped RNG cursors.
use super::*;

const ROOT: &str = r#"
    return {step(f){
        f.state.roll=f.draw("salt")
        if(f.tick===8)f.schedule("root",1)
        if(f.due.length)f.state.fired=f.tick
        f.event("stamp",{roll:f.state.roll})
        return {}
    }}
"#;
const MOTION: &str = r#"
    function onTimer(c){c.state.starts++}
    function onTick(c){
        const n=Math.floor(c.draw("step")*90)
        c.state.n=n
        c.change(c.me,{translation:[n/10,0,0]})
        c.write(c.me,"counter",{n})
        c.event("motion",{id:c.id,n})
        if(c.tick===8)c.schedule("sample",1)
        if(c.id==="a")c.send("b","ping",n)
        if(c.id==="b"&&c.input.fail){
            if(c.input.fail<0)throw Error("controlled failure")
            let total=n
            for(let i=0;i<500000;i++)total=(total+i)%1000003
            c.state.n=total
        }
    }
    return {onTick,onTimer}
"#;
fn project() -> Project {
    let mut project = build(ROOT, MOTION, false);
    let motion = project
        .game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .behaviors
        .get_mut("motion")
        .unwrap();
    motion.budget = 12000;
    motion.publish.insert("ping".into());
    project
}

#[test]
fn stateful_fault_retires_vm_and_drops_all_uncommitted_work() {
    for (mode, reason) in [(-1, "controlled failure"), (1, "StepExceeded")] {
        let project = project();
        let mut r = run(&project);
        r.advance(8).unwrap();
        let clean = r.recording();
        let prior = r.state.clone();
        let effects = fingerprint(&(&r.events, &r.receipts));
        let store = prior.play.as_ref().unwrap().sdk.as_ref().unwrap();
        assert!(store.streams.contains_key("salt"));
        assert!(
            store.members["b"].bindings["move"]
                .streams
                .contains_key("step")
        );
        assert_eq!(store.queue.len(), 1);
        assert_eq!(store.timers.len(), 3);
        r.control(json!({"fail":mode})).unwrap();
        let held = r.recording();
        let stop = r.step().unwrap_err();
        for expected in [
            "tick 9",
            "module motion",
            "script motion",
            "handler onTick",
            "owner b/move",
            "budget 12000",
            "axes-9",
            reason,
        ] {
            assert!(stop.contains(expected), "missing {expected} in {stop}");
        }
        let inspect = |r: &Run| {
            assert_eq!(r.state, prior);
            assert_eq!(r.horizon, 8);
            assert_eq!(r.recording(), held);
            assert_eq!(fingerprint(&(&r.events, &r.receipts)), effects);
            assert_eq!(r.rules.heap_bytes(), 0);
            assert_eq!(r.paused_error.as_deref(), Some(stop.as_str()));
        };
        inspect(&r);
        assert!(
            r.rules
                .frame(&json!({}))
                .unwrap_err()
                .contains("invalidated")
        );
        assert_eq!(r.step().unwrap_err(), stop);
        inspect(&r);
        r.seek(8).unwrap();
        assert_eq!(r.step().unwrap_err(), stop);
        inspect(&r);
        r.restore(&held).unwrap();
        assert_eq!(r.step().unwrap_err(), stop);
        inspect(&r);
        r.restore(&clean).unwrap();
        r.advance(8).unwrap();
        let mut control = run(&project);
        control.advance(16).unwrap();
        assert_eq!(control.state, r.state);
        assert_eq!(control.recording(), r.recording());
        assert_eq!(fingerprint(&control.events), fingerprint(&r.events));
        let recovered = r.state.play.as_ref().unwrap();
        assert_eq!(recovered.state["fired"], 9);
        assert_eq!(
            recovered.sdk.as_ref().unwrap().members["b"].bindings["move"].state["starts"],
            1
        );
    }
}

#[test]
fn a_batch_fault_identifies_the_active_binding_and_preserves_the_queue() {
    let project = build(
        ROOT,
        r#"
        return {
          onSpawn(c){c.schedule("ping",1)},
          onTimer(c){
            if(c.id==="b")throw Error("second owner")
            c.state.starts++
          },
          onBatch(f,rows){for(const c of rows)c.state.n++}
        }
    "#,
        true,
    );
    let mut r = run(&project);
    r.step().unwrap();
    let before = r.state.clone();
    let stop = r.step().unwrap_err();
    assert!(stop.contains("handler onTimer, binding b/move"), "{stop}");
    assert_eq!(r.state, before);
}

#[test]
fn gameplay_refuses_ambient_time_random_and_async_interfaces() {
    for (expression, identifier) in [
        ("Date.now()", "Date"),
        ("Math.random()", "random"),
        ("globalThis", "globalThis"),
        ("new Promise()", "Promise"),
        ("setTimeout(()=>{},0)", "setTimeout"),
        ("eval('1')", "eval"),
    ] {
        let source = format!("return {{step(){{return {expression}}}}}");
        let error = cook_rules(&source).unwrap_err();
        assert!(
            error.contains("unsupported gameplay identifier") && error.contains(identifier),
            "{error}"
        );
    }
    let source = "return {step(){return {state:{roll:1}}}}";
    assert!(cook_rules(&format!("{source}{}", " ".repeat(70 * 1024))).is_ok());
    // Large gameplay scripts beyond the legacy 288 KiB ceiling cook cleanly.
    assert!(cook_rules(&format!("{source}{}", " ".repeat(crate::MAX_COOKED_GAMEPLAY_BYTES))).is_ok());
}

#[test]
fn gameplay_accepts_forbidden_words_as_plain_text() {
    for expression in [
        r#"'console-'+'tab'"#,
        r#"["console","import","Promise","random",'async'].join()"#,
        r#""the constructor's prototype""#,
        r#""\"Date\" \\""#,
        r#"`console ${1+1} Date ${`await ${2}`} eval`"#,
        "1 // console.log, it's a `Date\n",
        "1 /* import ` ' ${ constructor */",
        "1 /* export\n * the rules */",
        "[3,1]\n// not a random pick: the nearest chain wins\n.map(x=>x)\n/* no Date */ .filter(x=>x>1)",
        "`${1 /* console */}${2 // eval\n}`",
        r#""é console 日本 🚀""#,
        r#"{label:"random",é:"console"}"#,
        r#"/['"`]/.test("x") ? "console" : 'Date'"#,
        r#"f.key==="eval""#,
    ] {
        let source = format!("return {{step(f){{return {{v:{expression}}}}}}}");
        let code = cook_rules(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
        Rules::new(&code).unwrap().frame(&json!({})).unwrap();
    }
}

#[test]
fn gameplay_refuses_forbidden_names_reached_through_text() {
    for (expression, identifier) in [
        ("`${Date.now()}`", "Date"),
        ("`a${`b${console}`}`", "console"),
        ("`${(x)=>x}// `+Date.now()", "Date"),
        ("`${(a)}//`+Date.now()+`${(a)}`", "Date"),
        ("/[`'\"/*]/.test(Date)", "Date"),
        ("f['constructor']", "constructor"),
        ("f?.[\"constructor\"]", "constructor"),
        ("f[`constructor`]", "constructor"),
        ("f['__proto__']", "__proto__"),
        ("f['\\x63onstructor']", "constructor"),
        ("f['\\u{63}onstructor']", "constructor"),
        ("f['con\\\nstructor']", "constructor"),
        ("f['construc'+'tor']", "constructor"),
        ("f['con'+('struc'+`t${'o'}r`)]", "constructor"),
        ("Math['ran'+'dom']()", "random"),
        ("f['Date']", "Date"),
        ("{'__proto__':f}", "__proto__"),
        ("{['proto'+'type']:f}", "prototype"),
        ("(({'constructor':c})=>c)(f)", "constructor"),
        ("(({['construc'+'tor']:c})=>c)(f)", "constructor"),
        ("(k=>f[k])('constructor')", "constructor"),
        ("'constructor' in f", "constructor"),
        ("class{'constructor'(){}}", "constructor"),
        ("class{#prototype=1}", "prototype"),
        ("f.c\\u006fnstructor", "escapes"),
        ("D\\u{61}te.now()", "escapes"),
        ("__engineLibr\\u0061ry", "escapes"),
        ("import('x')", "import"),
        ("(async()=>1)()", "async"),
        ("éDate", "Date"),
    ] {
        let source = format!("return {{step(f){{return {{v:{expression}}}}}}}");
        let error = cook_rules(&source).expect_err(&source);
        assert!(
            error.contains("unsupported gameplay identifier") && error.contains(identifier),
            "{source}: {error}"
        );
    }
}

/// Line and column count characters in the author's own file, from one.
#[test]
fn a_refused_name_is_reported_where_its_author_wrote_it() {
    let project = |game: &str, behavior: &str, library: &str| {
        let mut p = build(game, behavior, false);
        p.scripts.insert("helpers".into(), library.into());
        let sdk = p.game.play.as_mut().unwrap().sdk.as_mut().unwrap();
        sdk.libraries.insert("m".into(), "helpers".into());
        cook_rules(&sdk::link(&p, game).unwrap())
    };
    let game = "// export random\nreturn {step(){return {}}}";
    let behavior = "/* a random Date */\nreturn {}";
    let library = "// __engineFreeze, import\nconst a = 1\nreturn {a}";
    project(game, behavior, library).unwrap();
    for (name, place, result) in [
        ("Date", "scripts/orders.psy:2:30", project("// random\nreturn {step(){return {v:`é${Date}`}}}", behavior, library)),
        ("random", "scripts/motion.psy:3:12", project(game, "// eval\n\nlet a=Math.random\nreturn {}", library)),
        ("console", "scripts/helpers.psy:2:9", project(game, behavior, "const a=1\nreturn {console,a}")),
        ("eval", "scripts/helpers.psy:1:9", project(game, behavior, "const a=eval\nreturn {a}")),
        ("Date", "scripts/helpers.psy:2:6", project(game, behavior, "let n=0\nn=n+ Date\nreturn {n}")),
        ("export", "scripts/motion.psy:2:1", project(game, "return {}\nexport const a=1", library)),
        ("await", "scripts/motion.psy:2:9", project(game, "// await\nconst a=await  go()\nreturn {}", library)),
        ("import", "scripts/helpers.psy:1:1", project(game, behavior, "import a from 'b'\nreturn {}")),
        ("prototype", "scripts/orders.psy:1:19", project("return {step(f){f['proto'+'type']}}", behavior, library)),
        ("__engineFreeze", "scripts/orders.psy:1:17", project("return {step(f){__engineFreeze(f)}}", behavior, library)),
        ("random", "line 2:11", cook_rules("// Date\nreturn {v:random}")),
    ] {
        let error = result.unwrap_err();
        assert!(error.starts_with(&format!("{place} unsupported gameplay identifier {name}")), "{error}");
    }
    let error = project(game, "return {}\nlet = = 1", library).unwrap_err();
    assert!(error.starts_with("scripts/motion.psy:2:") && error.contains("SyntaxError"), "{error}");
    // Nor is the author blamed for a call that the linker wrote.
    let error = project("return {step(){return {}}", behavior, library).unwrap_err();
    assert!(error.contains("SyntaxError") && !error.contains("identifier"), "{error}");
}

#[test]
fn a_write_to_a_built_in_is_refused_with_its_place_and_name() {
    for (body, name) in [
        ("Math.clamp=(x)=>x", "Math.clamp"),
        ("Math['clamp']=1", "Math.clamp"),
        ("Math.n++", "Math.n"),
        ("Math.max.n??=1", "Math.max.n"),
        ("delete Math.max", "Math.max"),
        ("[].push.n=1", "Array.push.n"),
        ("''.at.n=1", "String.at.n"),
        ("const M=Math,x=M.max;x.n=1", "Math.max.n"),
        ("Object.assign(Math,{a:1})", "Math"),
        ("Object.defineProperty(JSON,'a',{})", "JSON"),
    ] {
        let error = cook_rules(&format!("// é\nreturn {{step(f){{{body}}}}}")).unwrap_err();
        assert!(error.starts_with("line 2:") && error.contains(&format!("cannot change {name}: ")), "{body}: {error}");
    }
    let error = cook_rules("return {step(){return {v:(s=>s)`a`}}}").unwrap_err();
    assert!(error.starts_with("line 1:26 cannot use a tagged template"), "{error}");
    let error = cook_rules("return {step(){return {v:require('Math')}}}").unwrap_err();
    assert!(error.starts_with("line 1:26 unsupported gameplay identifier require"), "{error}");
    // The same words for a script's own values.
    let source = "function require(x){return x}\nreturn {step(){const Math={},o={max:{}};Math.n=1;o.max.n=2;o.require=3;\
        const a=[1];a.n=4;const m=new Map;m.k=5;return {v:[Math.n,o.max.n,require(o.require),a.n,m.k,String.raw`\\d`]}}}";
    let out = Rules::new(&cook_rules(source).unwrap()).unwrap().frame(&json!({})).unwrap();
    assert_eq!(out["v"], json!([1, 2, 3, 4, 5, "\\d"]));
}

/// No reading of the source can see these keys, so they must lead nowhere.
#[test]
fn a_key_assembled_at_run_time_cannot_reach_shared_state() {
    const KEYS: &str = "const C=['construc','tor'].join(''),P=['proto','type'].join('');";
    for (body, reason) in [
        ("Math[['ran','dom'].join('')]()", "Gameplay randomness"),
        ("f.step[C]('return 1')()", "Function constructor"),
        ("f[C][P].n=1", "not extensible"),
        ("f[C].n=1", "not extensible"),
        ("[][C][P].push=1", "read only"),
        ("''[C][P].n=1", "not extensible"),
        ("(()=>1)[C][P].n=1", "not extensible"),
        ("/./[C][P].n=1", "not extensible"),
        ("(function*(){})()[C][P].n=1", "not extensible"),
        ("[].values()[C][P].n=1", "not extensible"),
        ("new Map()[C][P].n=1", "not extensible"),
        ("new Uint8Array(1).buffer[C][P].n=1", "not extensible"),
        ("Error()[C][P].n=1", "not extensible"),
        ("f[['__pro','to__'].join('')].n=1", "undefined"),
    ] {
        let source = format!(
            "return {{step(f){{if(!f.go)return{{}};f.step=()=>1;{KEYS}return {{v:{body}}}}}}}"
        );
        let code = cook_rules(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
        let error = Rules::new(&code).unwrap().frame(&json!({"go":true})).unwrap_err();
        assert!(error.contains(reason), "{body}: {error}");
    }
    // The same for what plain names reach, through a value the check cannot follow.
    for target in [
        "Math", "Math.max", "JSON.stringify", "isNaN", "[].push", "[].values().next", "new Map().get", "''.at",
        "Object.getOwnPropertyDescriptor(Object.getPrototypeOf(new Map()),'size').get", "Math[Symbol.toStringTag]||Math",
        "[][Symbol.iterator]", "(function*(){})().next", "Error", "String.raw", "__engineScene", "__engineUiRead",
    ] {
        let source = format!("return {{step(f){{if(!f.go)return{{}};const o=[{target}][0];o.n=(o.n||0)+1;return {{v:o.n}}}}}}");
        let code = cook_rules(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
        let error = Rules::new(&code).unwrap().frame(&json!({"go":true})).unwrap_err();
        assert!(error.contains("not extensible"), "{target}: {error}");
    }
    // Everything a script reaches is locked, whichever globals it names. Naming one can give out others.
    let walk = "const seen=new Set(all),open=[];for(const o of all){if(!Object.isFrozen(o))open.push(typeof o+' '+String(o?.name??o));\
        const p=Object.getPrototypeOf(o);if(p&&!seen.has(p)){seen.add(p);all.push(p)}\
        for(const k of [...Object.getOwnPropertyNames(o),...Object.getOwnPropertySymbols(o)]){const d=Object.getOwnPropertyDescriptor(o,k);\
        for(const v of [d.value,d.get,d.set])if(v&&(typeof v==='object'||typeof v==='function')&&!seen.has(v)){seen.add(v);all.push(v)}}}";
    let of = "const of=(...v)=>v.map(x=>Object.getPrototypeOf(x));const caught=f=>{try{f()}catch(e){return e}};";
    let core = "...of(1,'',true,0n,/a/,()=>1,function*(){},Object.getPrototypeOf(function*(){}()),[].values(),[].keys().map(x=>x),''[Symbol.iterator](),\
        'a'.matchAll(/a/g),Object.getOwnPropertySymbols(Object.getPrototypeOf([]))[0],caught(()=>null.a),caught(()=>[].at.a.b),\
        caught(()=>'a'.repeat(-1)),caught(()=>missing))";
    let mut programs = vec![core.to_string()];
    for name in psychoscript::global_names() {
        // Values without members, and names that no script can write.
        if !["undefined", "NaN", "Infinity"].contains(name) && cook_rules(&format!("return {{step(){{{name}}}}}")).is_ok() {
            programs.push(format!("{core},{name}"));
        }
    }
    programs.push(format!("{core},...of(new Uint8Array(1).buffer,Buffer.from('a'),Buffer.from('a').buffer,new TextEncoder().encode('a'))"));
    programs.push(format!("{core},...of(new URL('a:b').searchParams,new URL('a:b').searchParams.entries())"));
    programs.push(format!("{core},...of(new Headers().entries(),Array.fromAsync([]),new Map().entries(),new Set().entries())"));
    for all in programs {
        let source = format!("return {{step(){{{of}const all=[{all}];{walk};return {{open,n:all.length}}}}}}");
        let code = cook_rules(&source).unwrap_or_else(|e| panic!("{all}: {e}"));
        let out = Rules::new(&code).unwrap().frame(&json!({})).unwrap();
        assert_eq!(out["open"], json!([]), "{all}");
        assert!(out["n"].as_f64().unwrap() > 150., "{all}: {}", out["n"]);
    }
    // Overriding what an object inherits still works.
    let source = "return {step(){const e=Error('m');e.name='Mine';const o={};o.toString=()=>'own';\
        class A{get n(){return 2}} class B extends A{} return {v:[String(e),String(o),new B().n]}}}";
    let code = cook_rules(source).unwrap();
    let out = Rules::new(&code).unwrap().frame(&json!({})).unwrap();
    assert_eq!(out["v"], json!(["Mine: m", "own", 2]));
}
