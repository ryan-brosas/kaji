//! Trusted, fixed workspace and programs only. No general shell or sandbox.
use super::*;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, untagged)]
enum Args {
    Read {
        path: String,
        offset: usize,
        limit: usize,
    },
    Write {
        path: String,
        content: String,
    },
    Edit {
        path: String,
        base: u64,
        old: String,
        new: String,
    },
    Find {
        pattern: String,
    },
    Grep {
        pattern: String,
        literal: bool,
    },
    Bash {
        command: String,
    },
}

const FILE: &str = "note.txt";
const CHECK: &str = "IFS= read -r line < note.txt && [[ $line == ready ]] && printf 'ok'";
static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Workspace {
    root: PathBuf,
    version: u64,
    approved: bool,
    calls: usize,
    receipts: Vec<String>,
}

impl Workspace {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "kaji-tools-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self {
            root,
            version: 0,
            approved: false,
            calls: 0,
            receipts: vec![],
        }
    }

    fn call(&mut self, name: &str, raw: &str) -> Value {
        self.calls += 1;
        if self.calls > 12 || raw.len() > 4096 {
            return json!({"error":"limit"});
        }
        let Ok(args) = serde_json::from_str::<Args>(raw) else {
            return json!({"error":"schema"});
        };
        if matches!(name, "pi.write" | "pi.edit" | "pi.bash") && !self.approved {
            return json!({"error":"denied"});
        }
        let file = self.root.join(FILE);
        let result = match (name, args) {
            ("pi.find", Args::Find { pattern }) if pattern == "*.txt" => {
                let paths: Vec<_> = fs::read_dir(&self.root)
                    .unwrap()
                    .filter_map(|e| {
                        let name = e.unwrap().file_name();
                        (name == FILE).then_some(FILE)
                    })
                    .collect();
                json!({"paths":paths})
            }
            (
                "pi.grep",
                Args::Grep {
                    pattern,
                    literal: true,
                },
            ) if !pattern.is_empty() => {
                let Ok(text) = fs::read_to_string(&file) else {
                    return json!({"error":"unavailable"});
                };
                let hits: Vec<_> = text
                    .lines()
                    .enumerate()
                    .filter(|(_, line)| line.contains(&pattern))
                    .take(8)
                    .map(|(i, _)| json!({"path":FILE,"line":i+1}))
                    .collect();
                json!({"matches":hits})
            }
            (
                "pi.read",
                Args::Read {
                    path,
                    offset,
                    limit,
                },
            ) if path == FILE && offset > 0 && (1..=8).contains(&limit) => {
                let Ok(text) = fs::read_to_string(&file) else {
                    return json!({"error":"unavailable"});
                };
                let lines: Vec<_> = text.lines().skip(offset - 1).take(limit).collect();
                json!({"lines":lines,"base":self.version})
            }
            ("pi.write", Args::Write { path, content }) if path == FILE => {
                use std::io::Write;
                let Ok(mut out) = fs::File::create_new(&file) else {
                    return json!({"error":"exists"});
                };
                out.write_all(content.as_bytes()).unwrap();
                self.version += 1;
                json!({"base":self.version})
            }
            (
                "pi.edit",
                Args::Edit {
                    path,
                    base,
                    old,
                    new,
                },
            ) if path == FILE && !old.is_empty() => {
                if base != self.version {
                    return json!({"error":"stale"});
                }
                let Ok(text) = fs::read_to_string(&file) else {
                    return json!({"error":"unavailable"});
                };
                let Some(first) = text.find(&old) else {
                    return json!({"error":"missing"});
                };
                if text.rfind(&old) != Some(first) {
                    return json!({"error":"ambiguous"});
                }
                let tmp = self.root.join("staged");
                fs::write(&tmp, text.replacen(&old, &new, 1)).unwrap();
                fs::rename(tmp, file).unwrap();
                self.version += 1;
                json!({"base":self.version})
            }
            ("pi.bash", Args::Bash { command }) if command == CHECK => {
                let out = Command::new("/bin/bash")
                    .args(["--noprofile", "--norc", "-c", CHECK])
                    .env_clear()
                    .current_dir(&self.root)
                    .output()
                    .unwrap();
                json!({"exit":out.status.code(),"stdout":String::from_utf8(out.stdout).unwrap()})
            }
            _ => return json!({"error":"unsupported"}),
        };
        self.receipts.push(name.to_owned());
        result
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn guest(host: Rc<RefCell<Workspace>>, body: &'static str) -> rquickjs::Result<String> {
    run_with(body, move |name, raw| host.borrow_mut().call(name, raw))
}

fn seed(text: &str) -> Workspace {
    let mut w = Workspace::new();
    w.approved = true;
    assert_eq!(
        w.call("pi.write", &json!({"path":FILE,"content":text}).to_string())["base"],
        1
    );
    w
}

#[test]
fn guest_composes_six_real_operations() {
    let h = Rc::new(RefCell::new(Workspace::new()));
    h.borrow_mut().approved = true;
    let result=guest(h.clone(),r#"
        await call("pi.write",{path:"note.txt",content:"draft\nsecond\n"});
        const [path]=(await call("pi.find",{pattern:"*.txt"})).paths;
        const [hit]=(await call("pi.grep",{pattern:"draft",literal:true})).matches;
        const page=await call("pi.read",{path,offset:hit.line,limit:1});
        await call("pi.edit",{path,base:page.base,old:page.lines[0],new:"ready"});
        return await call("pi.bash",{command:"IFS= read -r line < note.txt && [[ $line == ready ]] && printf 'ok'"});
    "#).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap(),
        json!({"exit":0,"stdout":"ok"})
    );
    assert_eq!(
        h.borrow().receipts,
        [
            "pi.write", "pi.find", "pi.grep", "pi.read", "pi.edit", "pi.bash"
        ]
    );
}

#[test]
fn direct_and_guest_return_the_same_page() {
    let h = Rc::new(RefCell::new(seed("one\r\n二\r\n")));
    let direct = h
        .borrow_mut()
        .call("pi.read", r#"{"path":"note.txt","offset":2,"limit":1}"#);
    let result = guest(
        h,
        r#"return await call("pi.read",{path:"note.txt",offset:2,limit:1})"#,
    )
    .unwrap();
    assert_eq!(direct, json!({"base":1,"lines":["二"]}));
    assert_eq!(direct, serde_json::from_str::<Value>(&result).unwrap());
}

#[test]
fn revoked_mutations_fail_on_both_routes() {
    let mut w = seed("draft");
    w.approved = false;
    assert_eq!(
        w.call("pi.bash", &json!({"command":CHECK}).to_string())["error"],
        "denied"
    );
    let h = Rc::new(RefCell::new(w));
    assert!(
        guest(
            h.clone(),
            r#"return await call("pi.edit",{path:"note.txt",base:1,old:"draft",new:"ready"})"#
        )
        .is_err()
    );
    assert_eq!(h.borrow().receipts, ["pi.write"]);
}

#[test]
fn stale_overlapping_and_duplicate_writes_preserve_bytes() {
    let mut w = seed("aaa");
    for (base, old, reason) in [
        (0, "aaa", "stale"),
        (1, "aa", "ambiguous"),
        (1, "z", "missing"),
    ] {
        assert_eq!(
            w.call(
                "pi.edit",
                &json!({"path":FILE,"base":base,"old":old,"new":"x"}).to_string()
            )["error"],
            reason
        );
    }
    assert_eq!(
        w.call("pi.write", r#"{"path":"note.txt","content":"x"}"#)["error"],
        "exists"
    );
    assert_eq!(fs::read_to_string(w.root.join(FILE)).unwrap(), "aaa");
}

#[test]
fn reject_extra_fields_wrong_paths_and_unlisted_commands() {
    let mut w = seed("draft");
    for (name, raw) in [
        ("pi.find", r#"{"pattern":"*.txt","extra":true}"#),
        ("pi.read", r#"{"path":"other","offset":1,"limit":1}"#),
        ("pi.bash", r#"{"command":"pwd"}"#),
    ] {
        assert!(w.call(name, raw).get("error").is_some());
    }
    assert_eq!(w.receipts, ["pi.write"]);
}

#[test]
fn nonzero_exit_is_a_result() {
    let mut w = seed("draft\n");
    let result = w.call("pi.bash", &json!({"command":CHECK}).to_string());
    assert_eq!(result, json!({"exit":1,"stdout":""}));
    assert_eq!(w.receipts, ["pi.write", "pi.bash"]);
}
