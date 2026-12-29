use anyhow::{bail, ensure, Context, Result};
use chrono::{Days, NaiveDate};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::{env, fs};

type Date = NaiveDate;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    id: String,
    source: String,
    cost: i64,
    lead: u32,
    safety: i64,
    minimum: i64,
    multiple: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Flow {
    reference: String,
    part: String,
    kind: String,
    day: Date,
    qty: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    parts: Vec<Part>,
    bom: Vec<(String, String, i64)>,
    flows: Vec<Flow>,
}

fn import(tx: &Transaction, data: Scenario) -> Result<()> {
    for p in data.parts {
        ensure!(!p.id.trim().is_empty(), "empty part");
        tx.execute(
            "INSERT INTO part VALUES(?,?,?,?,?,?,?)",
            params![p.id, p.source, p.cost, p.lead, p.safety, p.minimum, p.multiple],
        )?;
    }
    for (parent, child, qty) in data.bom {
        tx.execute("INSERT INTO bom VALUES(?,?,?)", params![parent, child, qty])?;
    }
    for f in data.flows {
        ensure!(!f.reference.trim().is_empty(), "empty flow reference");
        tx.execute(
            "INSERT INTO flow VALUES(?,?,?,?,?)",
            params![f.reference, f.part, f.kind, f.day.to_string(), f.qty],
        )?;
    }
    graph(tx)?;
    Ok(())
}

fn post(
    tx: &Transaction,
    reference: &str,
    day: Date,
    kind: &str,
    part: &str,
    qty: i64,
) -> Result<()> {
    ensure!(
        qty > 0 && !reference.trim().is_empty(),
        "positive quantity and reference required"
    );
    let (sign, other) = match kind {
        "opening" => (1, "3000"),
        "receive" => (1, "2100"),
        "issue" => (-1, "1250"),
        "complete" => (1, "1250"),
        "ship" => (-1, "5100"),
        _ => bail!("unknown movement {kind}"),
    };
    let cost: i64 = tx.query_row("SELECT cost FROM part WHERE id=?", [part], |r| r.get(0))?;
    let delta = qty * sign;
    let date = day.to_string();
    let existing: i64 = tx.query_row(
        "SELECT count(*) FROM movement WHERE ref=? AND day=? AND kind=? AND part=? AND delta=?",
        params![reference, date, kind, part, delta],
        |r| r.get(0),
    )?;
    if existing == 1 {
        return Ok(());
    }
    let amount = delta.checked_mul(cost).context("valuation overflow")?;
    let (stock, last): (i64, Option<String>) = tx.query_row(
        "SELECT coalesce(sum(delta),0),max(day) FROM movement WHERE part=?",
        [part],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        last.as_ref().is_none_or(|d| d <= &date),
        "post stock in date order per part"
    );
    ensure!(
        stock.checked_add(delta).context("stock overflow")? >= 0,
        "insufficient stock"
    );
    tx.execute(
        "INSERT INTO movement VALUES(?,?,?,?,?,?)",
        params![reference, date, kind, part, delta, cost],
    )?;
    for (acct, value) in [("1200", amount), (other, -amount)] {
        tx.execute(
            "INSERT INTO journal VALUES(?,?,?)",
            params![reference, acct, value],
        )?;
    }
    Ok(())
}

type Edges = BTreeMap<String, Vec<(String, i64)>>;
fn graph(tx: &Transaction) -> Result<(Vec<String>, Edges)> {
    let mut counts = BTreeMap::new();
    let mut sources = BTreeMap::new();
    let mut parts = tx.prepare("SELECT id,source FROM part")?;
    for row in parts.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, source) = row?;
        counts.insert(id.clone(), 0usize);
        sources.insert(id, source);
    }
    let mut edges = Edges::new();
    let mut stmt = tx.prepare("SELECT parent,child,qty FROM bom ORDER BY parent,child")?;
    for row in stmt.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?))
    })? {
        let (parent, child, qty) = row?;
        ensure!(
            sources.get(&parent).map(String::as_str) == Some("make"),
            "BOM parent {parent} must be manufactured"
        );
        *counts.get_mut(&child).context("unknown component")? += 1;
        edges.entry(parent).or_default().push((child, qty));
    }
    let mut ready: BTreeSet<_> = counts
        .iter()
        .filter(|(_, n)| **n == 0)
        .map(|(k, _)| k.clone())
        .collect();
    let mut order = Vec::new();
    while let Some(p) = ready.pop_first() {
        for (child, _) in edges.get(&p).into_iter().flatten() {
            let n = counts.get_mut(child).unwrap();
            *n -= 1;
            if *n == 0 {
                ready.insert(child.clone());
            }
        }
        order.push(p);
    }
    ensure!(order.len() == counts.len(), "cyclic bill of materials");
    Ok((order, edges))
}

fn plan(tx: &Transaction, asof: Date) -> Result<i64> {
    let (order, edges) = graph(tx)?;
    tx.execute("INSERT INTO run(asof) VALUES(?)", [asof.to_string()])?;
    let run = tx.last_insert_rowid();
    let mut events: BTreeMap<String, BTreeMap<Date, i128>> = BTreeMap::new();
    let mut stmt=tx.prepare("SELECT f.part,f.day,(CASE f.kind WHEN 'supply' THEN 1 ELSE -1 END)*(f.qty-coalesce((SELECT sum(abs(m.delta)) FROM settlement s JOIN movement m ON m.ref=s.movement WHERE s.flow=f.ref AND m.day<=?),0)) FROM flow f")?;
    for row in stmt.query_map([asof.to_string()], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (p, d, q) = row?;
        *events
            .entry(p)
            .or_default()
            .entry(d.parse::<Date>()?.max(asof))
            .or_default() += i128::from(q);
    }
    for p in order {
        let (source, lead, safety, min, mult): (String, u32, i64, i64, i64) = tx.query_row(
            "SELECT source,lead,safety,minimum,multiple FROM part WHERE id=?",
            [&p],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        let stock: i64 = tx.query_row(
            "SELECT coalesce(sum(delta),0) FROM movement WHERE part=? AND day<=?",
            params![p, asof.to_string()],
            |r| r.get(0),
        )?;
        let mut balance = i128::from(stock);
        let mut dates = events.remove(&p).unwrap_or_default();
        dates.entry(asof).or_default();
        for (due, net) in dates {
            balance += net;
            let need = i128::from(safety) - balance;
            if need <= 0 {
                continue;
            }
            let m = i128::from(mult);
            let qty = i64::try_from(((need.max(min.into()) + m - 1) / m) * m)?;
            let release = due
                .checked_sub_days(Days::new(lead.into()))
                .context("lead time outside calendar")?;
            let action = if source == "make" { "job" } else { "purchase" };
            tx.execute(
                "INSERT INTO suggestion VALUES(?,?,?,?,?,?)",
                params![run, p, qty, due.to_string(), release.to_string(), action],
            )?;
            balance += i128::from(qty);
            for (child, per) in edges.get(&p).into_iter().flatten() {
                let usage = qty.checked_mul(*per).context("BOM quantity overflow")?;
                *events
                    .entry(child.clone())
                    .or_default()
                    .entry(release.max(asof))
                    .or_default() -= i128::from(usage);
            }
        }
    }
    Ok(run)
}

fn record(
    tx: &Transaction,
    reference: &str,
    date: Date,
    kind: &str,
    part: &str,
    qty: i64,
    flow: Option<&String>,
) -> Result<()> {
    let prior: Option<String> = tx.query_row(
        "SELECT (SELECT flow FROM settlement WHERE movement=?)",
        [reference],
        |r| r.get(0),
    )?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM movement WHERE ref=?)",
        [reference],
        |r| r.get(0),
    )?;
    if exists {
        ensure!(
            prior.as_ref() == flow,
            "reference reused with different flow"
        );
    }
    post(tx, reference, date, kind, part, qty)?;
    if let Some(f) = flow.filter(|_| !exists) {
        let required = match kind {
            "receive" | "complete" => "supply",
            "ship" | "issue" => "demand",
            _ => bail!("opening cannot fulfill a flow"),
        };
        let remaining:i64=tx.query_row("SELECT qty-coalesce((SELECT sum(abs(m.delta)) FROM settlement s JOIN movement m ON m.ref=s.movement WHERE s.flow=f.ref),0) FROM flow f WHERE ref=? AND part=? AND kind=?",params![f,part,required],|r|r.get(0)).context("flow must match part and movement direction")?;
        ensure!(qty <= remaining, "posting exceeds open quantity");
        tx.execute("INSERT INTO settlement VALUES(?,?)", params![reference, f])?;
    }
    Ok(())
}

fn report(tx: &Transaction, run: i64) -> Result<()> {
    let asof: String = tx.query_row("SELECT asof FROM run WHERE id=?", [run], |r| r.get(0))?;
    println!("Run {run} | planning date {asof}\naction\tpart\tquantity\trelease\tdue\tstatus");
    let mut stmt = tx.prepare(
        "SELECT action,part,qty,release,due FROM suggestion WHERE run=? ORDER BY release,due,part",
    )?;
    let mut rows = stmt.query([run])?;
    while let Some(r) = rows.next()? {
        let release: String = r.get(3)?;
        let status = if release < asof {
            "expedite"
        } else {
            "planned"
        };
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            release,
            r.get::<_, String>(4)?,
            status
        );
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Voucher {
    reference: String,
    day: Date,
    memo: String,
    lines: Vec<(String, i64)>,
}

mod finance;
const HELP: &str = "local-erp DATABASE COMMAND
  init
  ui [PORT]
  import FILE.json
  post REFERENCE YYYY-MM-DD opening|receive|issue|complete|ship PART QTY [FLOW]
  plan YYYY-MM-DD
  show RUN
  journal VOUCHER.json
  trial YYYY-MM-DD
  demo";
fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" {
        println!("{HELP}");
        return Ok(());
    }
    ensure!(args.len() >= 2, "{HELP}");
    let mut db = Connection::open(&args[0])?;
    db.pragma_update(None, "foreign_keys", true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(include_str!("schema.sql"))?;
    if args[1] == "ui" {
        tx.commit()?;
        return finance::serve(
            db,
            args.get(2).map(|p| p.parse()).transpose()?.unwrap_or(8741),
        );
    }
    match (args[1].as_str(), args.len()) {
        ("init", 2) => {}
        ("import", 3) => import(&tx, serde_json::from_slice(&fs::read(&args[2])?)?)?,
        ("post", 7 | 8) => record(
            &tx,
            &args[2],
            args[3].parse()?,
            &args[4],
            &args[5],
            args[6].parse()?,
            args.get(7),
        )?,
        ("plan", 3) => {
            let id = plan(&tx, args[2].parse()?)?;
            report(&tx, id)?;
        }
        ("show", 3) => report(&tx, args[2].parse()?)?,
        ("journal", 3) => {
            let v: Voucher = serde_json::from_slice(&fs::read(&args[2])?)?;
            finance::journal(&tx, v, true)?;
        }
        ("trial", 3) => {
            let day: Date = args[2].parse()?;
            let mut stmt=tx.prepare("SELECT a.code,a.name,coalesce(sum(CASE WHEN j.day<=? THEN j.signed_cents ELSE 0 END),0) FROM account a LEFT JOIN ledger j ON j.account=a.code GROUP BY a.code ORDER BY a.code")?;
            let mut rows = stmt.query([day.to_string()])?;
            println!("account\tname\tnet debit (cents)");
            while let Some(r) = rows.next()? {
                println!(
                    "{}\t{}\t{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?
                );
            }
        }
        ("demo", 2) => {
            let count: i64 = tx.query_row("SELECT count(*) FROM part", [], |r| r.get(0))?;
            ensure!(count == 0, "use an empty database for demo");
            import(&tx, serde_json::from_str(include_str!("../example.json"))?)?;
            let date = "2026-12-01".parse()?;
            post(&tx, "OPEN-1", date, "opening", "ROLLER", 6)?;
            let run = plan(&tx, date)?;
            report(&tx, run)?;
        }
        _ => bail!("{HELP}"),
    }
    tx.commit()?;
    Ok(())
}
