# Local ERP

[![checks](https://github.com/Aim67TQ7/local-erp/actions/workflows/ci.yml/badge.svg)](https://github.com/Aim67TQ7/local-erp/actions/workflows/ci.yml)

A small double-entry accounting and material-planning system in Rust that keeps everything in a single SQLite file. It covers inventory accounting for distribution and manufacturing, balanced manual journals, payables and receivables, period close, and a time-phased material plan. All included data is synthetic.

## What is worth reading

**The ledger enforces accounting rules in code.** [`src/finance.rs`](src/finance.rs) rejects unbalanced journals, reserves inventory, payables and receivables accounts for their own workflows, and blocks period close while a subledger disagrees with its control account.

**One binary, no services.** SQLite is compiled in, the browser interface is embedded in the executable, and the server binds to loopback only. [`src/schema.sql`](src/schema.sql) is the whole data model in about 40 lines.

**Workflows are tested end to end.** [`tests/workflows.rs`](tests/workflows.rs) runs the real binary against a temporary database: plan, receive, build, ship and reconcile; voucher validation with rollback; and shared components netted across parents with cycle rejection.

## Run

```sh
cargo test
cargo run --release -- books.sqlite ui 8741
```

Then open http://127.0.0.1:8741 and select **Load sample books**.

## License

MIT. See [LICENSE](LICENSE).

---

# User guide

A finance-first Rust application with a browser interface and CLI using a single SQLite file. It supports inventory accounting for distribution and manufacturing, balanced manual journals, and a time-phased material plan. The included data is synthetic.

## Start Finance

Start the server as shown above. Control-C stops it. For separate blank books run `./local-erp another.sqlite ui 8742` and visit http://127.0.0.1:8742. All browser assets are embedded in Rust. The service binds to loopback and is intended for one local user.

1. In empty books select **Load sample books**. The selected month receives $25,000 opening cash, a $4,800 bill with $1,800 paid and a $9,600 invoice with $4,200 received.
2. Open General ledger to check trial balances, journal lines and monthly results. Add accounts using 1xxx assets, 2xxx liabilities, 3xxx equity, 4xxx revenue and 5xxx/6xxx expenses. Use one line per account in a journal. The browser reserves inventory, AP and AR for their workflows. Legacy CLI vouchers can post to AP or AR. Differences from subledger totals block close.
3. Enter supplier bills and customer invoices in their registers. Each invoice posts to one offset account. Select Pay or Receive to apply a full or partial amount. References must be unique. These actions record local entries only. Aging and outstanding balances are measured at the end of the month shown.
4. To reconcile the untouched sample, select all three cash movements and enter **27400.00**. For a carryover exercise, leave the $1,800 supplier payment unchecked and use **29200.00**. Finalize only after comparing the selected entries with the statement. Cash postings through that date lock immediately. Outstanding entries roll to the next statement.
5. Period close checks the ledger, AP, AR and the bank reconciliation. The first close locks all dates through the first statement end. Continue month by month. Finalized statements and closes are permanent in this version. Test in disposable books. To repeat the exercise, use a fresh filename and another port.

## Run the CLI worked example

From the package directory, use a fresh filename for the demo.

```sh
./local-erp demo.sqlite demo
./local-erp demo.sqlite trial 2026-12-01
./local-erp demo.sqlite show 1
```

An order for five conveyors requires twenty rollers. Six rollers are on hand and a firm PO covers three more. The planner suggests buying twelve in packs of four, leaving one roller after the build. The purchase releases December 5 and the job releases December 8 for delivery December 10. Running MRP saves a numbered suggestion set. It creates no ledger postings or firm orders.

## Post a receipt

```sh
./local-erp demo.sqlite post RECEIPT-1 2026-12-07 receive ROLLER 3 PO-202
./local-erp demo.sqlite trial 2026-12-07
./local-erp demo.sqlite plan 2026-12-07
```

At 2,500 cents each, the three rollers debit inventory and credit goods received clearing by 7,500 cents. Linking the receipt to PO-202 reduces its open supply by three. The new plan still calls for twelve. Its required release is now overdue. Use the flow reference when fulfilling an open demand or supply. Omit it for an independent movement.

## Books and inventory

Each stock posting commits its quantity, journal lines, and optional order fulfillment in one transaction. Positive ledger amounts are debits. Negative amounts are credits. Costs and journal amounts are integer cents in a single currency. Each part uses one whole-unit inventory measure.

| Stock movement | Debit | Credit |
| --- | --- | --- |
| opening | Inventory | Opening equity |
| receive | Inventory | Goods received clearing |
| issue | Work in process | Inventory |
| complete | Inventory | Work in process |
| ship | Cost of goods sold | Inventory |

Posting a shipment recognizes inventory cost. Post the sale separately with a journal debiting receivables and crediting sales. For legacy CLI compatibility, the following direct posting bypasses AP detail and can block close. Use the UI for routine invoices. To test this mismatch in separate books, save this supplier invoice as invoice.json, then run `./local-erp demo.sqlite journal invoice.json`.

```json
{"reference":"INV-202","day":"2026-12-07","memo":"Supplier invoice for three rollers","lines":[["2100",7500],["2000",-7500]]}
```

Read each journal line with `sqlite3 demo.sqlite 'SELECT * FROM ledger ORDER BY day,ref,account'`. The trial command reports account balances as of the requested end date. The engine rejects unbalanced vouchers, unknown accounts, manual entries to the inventory control account, negative resulting stock, duplicate vouchers, and out-of-sequence stock postings for the same part. Repeating an identical stock posting is idempotent. Its reference cannot be reused with different data.

## Plan your own dataset

Use `init` on a new file. Import a JSON file following example.json with `import FILE`. Imports append unique parts, BOM edges, and firm flows as one transaction. Empty arrays allow incremental loads. Part IDs and references are case-sensitive. Record starting inventory using the opening movement. Open firm PO and job receipts use supply flows. Sales demand and outstanding material requirements on firm jobs use demand flows. Include each outstanding requirement exactly once. A planned job automatically generates component demand. A firm job needs explicit component demand. To firm a suggestion, enter its corresponding supply and any job material requirements together in an import and rerun.

MRP nets posted on-hand through the planning date, dated firm receipts, and demand by part and day. Overdue open flows roll forward to the planning date; overdue supply is assumed available that day. Validate expected receipt dates before relying on the plan. Same-day receipts are available to meet same-day demand. Shortages include safety stock, round up to the minimum order and lot multiple, and offset by calendar-day lead time. Components are required on the planned job release date, bounded by the planning date. Cyclic BOMs invalidate the entire import. There is one active BOM per part. Saved runs preserve suggestions; master data and open flows represent the current dataset.

## Scope and verification

This version assumes one company, site and currency, fixed standard costs, whole quantities, and infinite capacity. WIP is pooled. Differences between issue and completion costs remain in WIP until reconciled. The UI supports AP and AR open items, aging, one cash account with manual statement matching and monthly posting locks. It has no bank connection, tax engine, credit memos, automatic reversals, reopening, year-end retained earnings transfer, user roles or job-level costing. Cross-plant transfers, forecasting, finite scheduling, revision effectivity, fractional quantities, order rescheduling and automatic Epicor synchronization are outside this version. Results have been checked against the included examples. Matching a specific Epicor installation requires comparison against its configuration, source data and native MRP results.

## Build from source

With a current stable Rust toolchain and a C compiler, use `cargo test --locked` and `cargo build --locked --release`. The executable is target/release/local-erp. The CLI workflow tests exercise planning, receiving, issuing, completing, shipping, ledger reconciliation, journal validation, replay, and rollback. Keep backups of your SQLite file. Run examples against a separate file.
