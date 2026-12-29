use rusqlite::Connection;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

struct Case {
    root: PathBuf,
}
impl Case {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("local-erp-{}-{}", std::process::id(), name));
        fs::create_dir(&root).unwrap();
        Self { root }
    }
    fn call(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_local-erp"))
            .arg(self.root.join("books.db"))
            .args(args)
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let o = self.call(args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    }
    fn reject(&self, args: &[&str]) {
        assert!(!self.call(args).status.success());
    }
    fn sql(&self, q: &str) -> i64 {
        Connection::open(self.root.join("books.db"))
            .unwrap()
            .query_row(q, [], |r| r.get(0))
            .unwrap()
    }
    fn file(&self, name: &str, content: &str) -> String {
        let p = self.root.join(name);
        fs::write(&p, content).unwrap();
        p.to_str().unwrap().into()
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn plan_receive_build_ship_and_reconcile() {
    let c = Case::new("cycle");
    let plan = c.ok(&["demo"]);
    assert!(plan.contains("purchase\tROLLER\t12\t2026-12-05\t2026-12-08"));
    assert!(plan.contains("job\tCONVEYOR\t5\t2026-12-08\t2026-12-10"));
    let recv = [
        "post",
        "R1",
        "2026-12-07",
        "receive",
        "ROLLER",
        "3",
        "PO-202",
    ];
    c.ok(&recv);
    c.ok(&recv);
    c.reject(&[
        "post",
        "R2",
        "2026-12-07",
        "receive",
        "ROLLER",
        "1",
        "PO-202",
    ]);
    assert_eq!(c.sql("SELECT count(*) FROM movement"), 2);
    let rerun = c.ok(&["plan", "2026-12-07"]);
    assert!(rerun.contains("purchase\tROLLER\t12"));
    assert!(rerun.contains("expedite"));
    c.ok(&["post", "R3", "2026-12-08", "receive", "ROLLER", "12"]);
    c.ok(&["post", "I1", "2026-12-08", "issue", "ROLLER", "20"]);
    c.ok(&["post", "J1", "2026-12-10", "complete", "CONVEYOR", "5"]);
    c.ok(&[
        "post",
        "S1",
        "2026-12-10",
        "ship",
        "CONVEYOR",
        "5",
        "SO-101",
    ]);
    c.reject(&["post", "S2", "2026-12-10", "ship", "CONVEYOR", "1"]);
    c.ok(&["plan", "2026-12-10"]);
    assert_eq!(c.sql("SELECT count(*) FROM suggestion WHERE run=3"), 0);
    assert_eq!(c.sql("SELECT sum(signed_cents) FROM ledger"), 0);
    assert_eq!(
        c.sql("SELECT sum(signed_cents) FROM ledger WHERE account='1200'"),
        2500
    );
    assert_eq!(
        c.sql("SELECT sum(signed_cents) FROM ledger WHERE account='1250'"),
        0
    );
    assert_eq!(
        c.sql("SELECT sum(signed_cents) FROM ledger WHERE account='5100'"),
        50000
    );
    assert_eq!(c.ok(&["show", "1"]), plan);
}

#[test]
fn voucher_validation_and_rollback() {
    let c = Case::new("books");
    let write = |lines: &str| {
        c.file("voucher.json",&format!(r#"{{"reference":"AP-1","day":"2026-12-07","memo":"Supplier invoice","lines":{lines}}}"#))
    };
    for lines in [
        r#"[["2100",100],["2000",-99]]"#,
        r#"[["2100",100],["9999",-100]]"#,
        r#"[["1200",100],["2000",-100]]"#,
    ] {
        c.reject(&["journal", &write(lines)]);
    }
    let file = write(r#"[["2100",100],["2000",-100]]"#);
    c.ok(&["journal", &file]);
    c.reject(&["journal", &file]);
    assert_eq!(c.sql("SELECT count(*) FROM ledger"), 2);
    assert!(c
        .ok(&["trial", "2026-12-07"])
        .contains("2000\tAccounts payable\t-100"));
}

#[test]
fn shared_component_nets_all_parents_and_rejects_cycles() {
    let c = Case::new("bom");
    let file = c.file(
        "inputs.json",
        r#"{
      "parts":[
      {"id":"A","source":"make","cost":1,"lead":1,"safety":0,"minimum":0,"multiple":1},
      {"id":"B","source":"make","cost":1,"lead":1,"safety":0,"minimum":0,"multiple":1},
      {"id":"C","source":"buy","cost":1,"lead":1,"safety":2,"minimum":4,"multiple":5}],
      "bom":[["A","B",1],["B","C",2],["A","C",1]],
      "flows":[{"reference":"D","part":"A","kind":"demand","day":"2026-12-10","qty":3}]}"#,
    );
    c.ok(&["import", &file]);
    let cycle = c.file(
        "cycle.json",
        r#"{"parts":[],"flows":[],"bom":[["B","A",1]]}"#,
    );
    c.reject(&["import", &cycle]);
    c.ok(&["plan", "2026-12-01"]);
    assert_eq!(c.sql("SELECT sum(qty) FROM suggestion WHERE part='C'"), 15);
    assert_eq!(c.sql("SELECT count(*) FROM bom"), 3);
}
