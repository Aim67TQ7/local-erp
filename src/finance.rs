use super::*;
use serde_json::{json, Value};
use std::io::Read;
use tiny_http::{Method, Response, Server};

pub fn journal(tx: &Transaction, v: Voucher, system: bool) -> Result<()> {
    ensure!(
        !v.reference.trim().is_empty() && !v.memo.trim().is_empty(),
        "Reference and memo required"
    );
    ensure!(
        v.lines.len() >= 2 && v.lines.iter().map(|(_, v)| i128::from(*v)).sum::<i128>() == 0,
        "Journal must balance"
    );
    tx.execute(
        "INSERT INTO voucher VALUES(?,?,?)",
        params![v.reference, v.day.to_string(), v.memo],
    )?;
    for (acct, amount) in v.lines {
        ensure!(
            acct != "1200" && amount != 0,
            "Use a stock movement for inventory. Remove zero lines."
        );
        ensure!(
            system || !matches!(acct.as_str(), "1100" | "2000"),
            "Use the invoice or payment workflow for AP and AR"
        );
        tx.execute(
            "INSERT INTO voucher_line VALUES(?,?,?)",
            params![v.reference, acct, amount],
        )?;
    }
    Ok(())
}

fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {k}"))
}
fn money(v: &Value) -> Result<i64> {
    let n = v["amount"].as_i64().context("Enter cents")?;
    ensure!((1..=99999999999999).contains(&n), "Enter a positive amount");
    Ok(n)
}
fn total(db: &Connection, sql: &str, d: &str) -> Result<i64> {
    Ok(db.query_row(sql, [d], |r| r.get(0))?)
}
fn month_end(db: &Connection, d: &str) -> Result<String> {
    let date = d.parse::<Date>()?;
    ensure!(date.to_string() == d && d.len() == 10, "Invalid date");
    Ok(db.query_row(
        "SELECT date(?,'start of month','+1 month','-1 day')",
        [d],
        |r| r.get(0),
    )?)
}
fn controls(db: &Connection, d: &str) -> Result<Value> {
    let mut out = json!({});
    for (key,sql) in [
        ("net","SELECT coalesce(sum(signed_cents),0) FROM ledger WHERE day<=?1"),
        ("cash","SELECT coalesce(sum(signed_cents),0) FROM ledger WHERE day<=?1 AND account='1000'"),
        ("AP","SELECT coalesce(-sum(signed_cents),0) FROM ledger WHERE day<=?1 AND account='2000'"),
        ("AR","SELECT coalesce(sum(signed_cents),0) FROM ledger WHERE day<=?1 AND account='1100'"),
        ("openAP","SELECT coalesce(sum(i.amount-coalesce((SELECT sum(p.amount) FROM payment p JOIN voucher v ON v.ref=p.ref WHERE p.invoice=i.ref AND v.day<=?1),0)),0) FROM invoice i JOIN voucher v USING(ref) WHERE v.day<=?1 AND side='AP'"),
        ("openAR","SELECT coalesce(sum(i.amount-coalesce((SELECT sum(p.amount) FROM payment p JOIN voucher v ON v.ref=p.ref WHERE p.invoice=i.ref AND v.day<=?1),0)),0) FROM invoice i JOIN voucher v USING(ref) WHERE v.day<=?1 AND side='AR'"),
        ("reconciled","SELECT count(*) FROM statement WHERE day=?1"),
        ("closed","SELECT count(*) FROM period_close WHERE day>=?1"),
        ("cleared","SELECT coalesce(sum(signed_cents),0) FROM cleared JOIN voucher_line USING(ref) WHERE account='1000' AND statement<=?1"),
        ("bank","SELECT coalesce((SELECT balance FROM statement WHERE day<=?1 ORDER BY day DESC LIMIT 1),0)"),
        ("prior","SELECT coalesce((SELECT balance FROM statement WHERE day<?1 ORDER BY day DESC LIMIT 1),0)"),
        ("statementGap","SELECT CASE WHEN max(day) IS NULL OR date(max(day),'+1 day','start of month','+1 month','-1 day')=?1 THEN 0 ELSE 1 END FROM statement"),
        ("gap","SELECT CASE WHEN (max(day) IS NULL AND coalesce((SELECT min(day) FROM statement),?1)=?1) OR date(max(day),'+1 day','start of month','+1 month','-1 day')=?1 THEN 0 ELSE 1 END FROM period_close"),
        ("later","SELECT count(*) FROM statement WHERE day>?1")
    ] {out[key]=json!(total(db,sql,d)?);}
    Ok(out)
}
fn mutate(tx: &Transaction, v: Value) -> Result<()> {
    let op = field(&v, "op")?;
    if op == "journal" {
        return journal(tx, serde_json::from_value(v["entry"].clone())?, false);
    }
    if op == "account" {
        let code = field(&v, "code")?;
        ensure!(
            code.len() == 4
                && code.bytes().all(|b| b.is_ascii_digit())
                && matches!(code.as_bytes()[0], b'1'..=b'6'),
            "Use a four-digit code from 1000 to 6999"
        );
        tx.execute(
            "INSERT INTO account VALUES(?,?)",
            params![code, field(&v, "name")?],
        )?;
        return Ok(());
    }
    let d = field(&v, "day")?;
    let end = month_end(tx, d)?;
    let day = d.parse::<Date>()?;
    if op == "sample" {
        ensure!(
            total(tx, "SELECT count(*) FROM ledger WHERE ?1 IS NOT NULL", d)? == 0,
            "Sample requires empty books"
        );
        let start = format!("{}-01", &d[..7]);
        journal(
            tx,
            Voucher {
                reference: "OPEN".into(),
                day: start.parse()?,
                memo: "Opening cash".into(),
                lines: vec![("1000".into(), 2500000), ("3000".into(), -2500000)],
            },
            false,
        )?;
        for (side, party, number, amount, acct, paid) in [
            ("AP", "Summit Metals", "SM-104", 480000, "6000", 180000),
            ("AR", "Cedar Works", "CW-205", 960000, "4000", 420000),
        ] {
            mutate(
                tx,
                json!({"op":"invoice","day":start,"due":format!("{}-15",&d[..7]),"reference":number,"side":side,"party":party,"number":number,"account":acct,"amount":amount}),
            )?;
            mutate(
                tx,
                json!({"op":"pay","day":start,"reference":format!("PAY-{number}"),"invoice":number,"amount":paid}),
            )?;
        }
        return Ok(());
    }
    if op == "reconcile" || op == "close" {
        ensure!(d == end, "Select month end");
        let c = controls(tx, d)?;
        ensure!(c["closed"] == 0, "Period already closed");
        if op == "close" {
            ensure!(c["gap"] == 0, "Close the next open month first");
            ensure!(
                c["reconciled"] == 1 && c["bank"] == c["cleared"],
                "Reconcile cash first"
            );
            ensure!(
                c["net"] == 0 && c["AP"] == c["openAP"] && c["AR"] == c["openAR"],
                "Ledger and open items must agree"
            );
            tx.execute("INSERT INTO period_close(day) VALUES(?)", [d])?;
        } else {
            ensure!(
                c["later"] == 0 && c["reconciled"] == 0,
                "Statement already finalized through this date"
            );
            ensure!(
                c["statementGap"] == 0,
                "Reconcile the next month in order first"
            );
            let balance = v["balance"].as_i64().context("Enter statement balance")?;
            tx.execute(
                "INSERT INTO statement(day,balance) VALUES(?,?)",
                params![d, balance],
            )?;
            for reference in v["refs"].as_array().context("Missing cleared items")? {
                ensure!(tx.execute("INSERT INTO cleared SELECT ref,?1 FROM ledger WHERE ref=?2 AND day<=?1 AND account='1000'",params![d,reference.as_str().context("Invalid item")?])?==1,"Unknown or future cash entry");
            }
            ensure!(
                controls(tx, d)?["cleared"] == balance,
                "Statement difference must be zero"
            );
        }
        return Ok(());
    }
    let reference = field(&v, "reference")?.to_owned();
    let amount = money(&v)?;
    let (memo, lines) = match op {
        "invoice" => {
            let side = field(&v, "side")?;
            let account = field(&v, "account")?;
            let due = field(&v, "due")?.parse::<Date>()?;
            ensure!(due >= day, "Due date precedes invoice");
            let lines = match side {
                "AP" if account == "2100" || account.starts_with(['5', '6']) => {
                    vec![(account.into(), amount), ("2000".into(), -amount)]
                }
                "AR" if account.starts_with('4') => {
                    vec![("1100".into(), amount), (account.into(), -amount)]
                }
                _ => bail!("Select an eligible invoice account"),
            };
            (
                format!(
                    "{} · {} · {}",
                    side,
                    field(&v, "party")?,
                    field(&v, "number")?
                ),
                lines,
            )
        }
        "pay" => {
            let id = field(&v, "invoice")?;
            let (side,party,open,date):(String,String,i64,String)=tx.query_row("SELECT side,party,amount-coalesce((SELECT sum(amount) FROM payment WHERE invoice=i.ref),0),day FROM invoice i JOIN voucher USING(ref) WHERE i.ref=?",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
            ensure!(
                amount <= open && d >= date.as_str(),
                "Payment exceeds the open amount or predates the invoice"
            );
            let lines = if side == "AP" {
                vec![("2000".into(), amount), ("1000".into(), -amount)]
            } else {
                vec![("1000".into(), amount), ("1100".into(), -amount)]
            };
            (format!("{side} settlement · {party} · {id}"), lines)
        }
        _ => bail!("Unknown action"),
    };
    journal(
        tx,
        Voucher {
            reference: reference.clone(),
            day,
            memo,
            lines,
        },
        true,
    )?;
    if op == "invoice" {
        tx.execute(
            "INSERT INTO invoice VALUES(?,?,?,?,?,?)",
            params![
                reference,
                field(&v, "side")?,
                field(&v, "party")?,
                field(&v, "number")?,
                field(&v, "due")?.parse::<Date>()?.to_string(),
                amount
            ],
        )?;
    } else {
        tx.execute(
            "INSERT INTO payment VALUES(?,?,?)",
            params![reference, field(&v, "invoice")?, amount],
        )?;
    }
    Ok(())
}

fn snapshot(db: &Connection, d: &str) -> Result<Value> {
    let end = month_end(db, d)?;
    let mut data = controls(db, &end)?;
    data["end"] = json!(end);
    for (key,sql) in [
        ("accounts","SELECT code,name,coalesce(sum(signed_cents),0) balance FROM account LEFT JOIN ledger ON account=code AND day<=?1 GROUP BY code ORDER BY code"),
        ("ledger","SELECT day,ref,memo,account,signed_cents amount FROM ledger WHERE day<=?1 ORDER BY day DESC,ref,signed_cents DESC"),
        ("items","SELECT i.*,day,i.amount-coalesce((SELECT sum(amount) FROM payment JOIN voucher USING(ref) WHERE invoice=i.ref AND day<=?1),0) remaining FROM invoice i JOIN voucher USING(ref) WHERE day<=?1 ORDER BY due,i.ref"),
        ("entries","SELECT day,ref,memo,signed_cents amount,statement FROM ledger LEFT JOIN cleared USING(ref) WHERE account='1000' AND day<=?1 AND (statement IS NULL OR statement>=?1) ORDER BY day,ref"),
        ("history","SELECT day,created FROM period_close WHERE ?1 IS NOT NULL ORDER BY day DESC"),
        ("statements","SELECT * FROM statement WHERE ?1 IS NOT NULL ORDER BY day DESC")
    ] {
        let mut stmt=db.prepare(sql)?;
        let names:Vec<String>=stmt.column_names().iter().map(|s|s.to_string()).collect();
        let mut rows=stmt.query([&end])?;
        let mut list=Vec::new();
        while let Some(row)=rows.next()? {
            let mut item=json!({});
            for (i,name) in names.iter().enumerate(){
                use rusqlite::types::ValueRef::*;
                item[name]=match row.get_ref(i)?{Integer(n)=>json!(n),Text(s)=>json!(std::str::from_utf8(s)?),_=>Value::Null};
            }
            list.push(item);
        }
        data[key]=json!(list);
    }
    Ok(data)
}
pub fn serve(mut db: Connection, port: u16) -> Result<()> {
    let host = format!("127.0.0.1:{port}");
    let server = Server::http(&host).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Local ERP · http://{host}");
    for mut req in server.incoming_requests() {
        let header = |name: &'static str| {
            req.headers()
                .iter()
                .find(|h| h.field.equiv(name))
                .map(|h| h.value.as_str())
                .unwrap_or("")
        };
        let valid = header("Host") == host
            && (req.method() == &Method::Get
                || (header("Origin") == format!("http://{host}")
                    && header("Content-Type") == "application/json"));
        let html = req.url() == "/" && req.method() == &Method::Get;
        let result = (|| -> Result<String> {
            ensure!(valid, "Local requests only");
            if html {
                return Ok(include_str!("index.html").into());
            }
            if req.method() == &Method::Get {
                let date = req.url().strip_prefix("/state/").context("Unknown route")?;
                let tx = db.transaction()?;
                return Ok(snapshot(&tx, date)?.to_string());
            }
            ensure!(
                req.method() == &Method::Post && req.url() == "/action",
                "Unknown route"
            );
            let data = serde_json::from_reader(req.as_reader().take(1000000))?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            mutate(&tx, data)?;
            tx.commit()?;
            Ok("{}".into())
        })();
        let (status, body) = match result {
            Ok(s) => (200, s),
            Err(e) => (400, json!({"error":format!("{e:#}")}).to_string()),
        };
        let mime = if html {
            "text/html; charset=utf-8"
        } else {
            "application/json"
        };
        let mut response = Response::from_string(body).with_status_code(status);
        for (k, v) in [
            ("Content-Type", mime),
            ("Cache-Control", "no-store"),
            ("X-Frame-Options", "DENY"),
            ("X-Content-Type-Options", "nosniff"),
        ] {
            response.add_header(tiny_http::Header::from_bytes(k, v).unwrap());
        }
        let _ = req.respond(response);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn apply(db: &mut Connection, v: Value) -> Result<()> {
        let tx = db.transaction()?;
        mutate(&tx, v)?;
        Ok(tx.commit()?)
    }
    #[test]
    fn outstanding_payment_carries_and_close_locks_books() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        apply(&mut db, json!({"op":"sample","day":"2026-12-01"}))?;
        let close = json!({"op":"close","day":"2026-12-31"});
        assert!(apply(&mut db, close.clone()).is_err());
        let mut statement = json!({"op":"reconcile","day":"2026-12-31","balance":2920001,"refs":["OPEN","PAY-CW-205"]});
        assert!(apply(&mut db, statement.clone()).is_err());
        assert_eq!(controls(&db, "2026-12-31")?["cleared"], 0);
        statement["balance"] = json!(2920000);
        apply(&mut db, statement)?;
        apply(&mut db, close)?;
        assert!(apply(&mut db,json!({"op":"pay","invoice":"SM-104","day":"2026-12-31","reference":"LATE","amount":100})).is_err());
        let mut next =
            json!({"op":"reconcile","day":"2027-02-28","balance":2740000,"refs":["PAY-SM-104"]});
        assert!(apply(&mut db, next.clone()).is_err());
        next["day"] = json!("2027-01-31");
        apply(&mut db, next)?;
        apply(&mut db, json!({"op":"close","day":"2027-01-31"}))?;
        assert_eq!(controls(&db, "2027-01-31")?["bank"], 2740000);
        Ok(())
    }
    #[test]
    fn overpayment_and_duplicate_invoice_roll_back() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        apply(&mut db, json!({"op":"sample","day":"2026-12-01"}))?;
        assert!(apply(&mut db,json!({"op":"pay","invoice":"SM-104","day":"2026-12-12","reference":"EXCESS","amount":300001})).is_err());
        assert!(apply(&mut db,json!({"op":"invoice","side":"AP","party":"summit metals","number":"sm-104","amount":500,"account":"6000","reference":"REPEAT","day":"2026-12-02","due":"2026-12-22"})).is_err());
        let state = snapshot(&db, "2026-12-01")?;
        assert_eq!(state["AP"], 300000);
        assert_eq!(state["openAP"], 300000);
        assert_eq!(state["ledger"].as_array().unwrap().len(), 10);
        Ok(())
    }
}
