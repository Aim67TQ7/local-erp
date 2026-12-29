CREATE TABLE IF NOT EXISTS account(code TEXT PRIMARY KEY, name TEXT NOT NULL);
INSERT OR IGNORE INTO account VALUES
('1200','Inventory'),('1250','Work in process'),('2100','Goods received clearing'),
('3000','Opening equity'),('5100','Cost of goods sold');
CREATE TABLE IF NOT EXISTS part(id TEXT PRIMARY KEY, source TEXT NOT NULL CHECK(source IN ('make','buy')),
 cost INTEGER NOT NULL CHECK(cost>0), lead INTEGER NOT NULL CHECK(lead>=0),
 safety INTEGER NOT NULL CHECK(safety>=0), minimum INTEGER NOT NULL CHECK(minimum>=0),
 multiple INTEGER NOT NULL CHECK(multiple>0));
CREATE TABLE IF NOT EXISTS bom(parent TEXT REFERENCES part, child TEXT REFERENCES part, qty INTEGER NOT NULL CHECK(qty>0), PRIMARY KEY(parent,child));
CREATE TABLE IF NOT EXISTS flow(ref TEXT PRIMARY KEY, part TEXT NOT NULL REFERENCES part, kind TEXT NOT NULL CHECK(kind IN ('demand','supply')), day TEXT NOT NULL, qty INTEGER NOT NULL CHECK(qty>0));
CREATE TABLE IF NOT EXISTS movement(ref TEXT PRIMARY KEY, day TEXT NOT NULL, kind TEXT NOT NULL, part TEXT NOT NULL REFERENCES part, delta INTEGER NOT NULL, cost INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS journal(ref TEXT NOT NULL REFERENCES movement, account TEXT NOT NULL REFERENCES account, signed_cents INTEGER NOT NULL, PRIMARY KEY(ref,account));
CREATE TABLE IF NOT EXISTS run(id INTEGER PRIMARY KEY, asof TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS suggestion(run INTEGER NOT NULL REFERENCES run, part TEXT NOT NULL REFERENCES part, qty INTEGER NOT NULL, due TEXT NOT NULL, release TEXT NOT NULL, action TEXT NOT NULL, PRIMARY KEY(run,part,due));
CREATE TABLE IF NOT EXISTS settlement(movement TEXT PRIMARY KEY REFERENCES movement, flow TEXT NOT NULL REFERENCES flow);
INSERT OR IGNORE INTO account VALUES ('1000','Cash'),('1100','Accounts receivable'),('2000','Accounts payable'),('4000','Sales'),('5200','Manufacturing variance');
CREATE TABLE IF NOT EXISTS voucher(ref TEXT PRIMARY KEY, day TEXT NOT NULL, memo TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS voucher_line(ref TEXT NOT NULL REFERENCES voucher, account TEXT NOT NULL REFERENCES account, signed_cents INTEGER NOT NULL, PRIMARY KEY(ref,account));
CREATE VIEW IF NOT EXISTS ledger AS
 SELECT m.day,m.ref,m.kind AS memo,j.account,j.signed_cents FROM journal j JOIN movement m ON j.ref=m.ref
 UNION ALL SELECT v.day,v.ref,v.memo,l.account,l.signed_cents FROM voucher_line l JOIN voucher v ON v.ref=l.ref;
INSERT OR IGNORE INTO account VALUES ('6000','Operating expenses'),('6100','Bank charges'),('6200','Rent');
CREATE TABLE IF NOT EXISTS invoice(
 ref TEXT PRIMARY KEY REFERENCES voucher, side TEXT NOT NULL CHECK(side IN ('AP','AR')),
 party TEXT NOT NULL COLLATE NOCASE, number TEXT NOT NULL COLLATE NOCASE,
 due TEXT NOT NULL, amount INTEGER NOT NULL CHECK(amount>0), UNIQUE(side,party,number));
CREATE TABLE IF NOT EXISTS payment(ref TEXT PRIMARY KEY REFERENCES voucher, invoice TEXT NOT NULL REFERENCES invoice, amount INTEGER NOT NULL CHECK(amount>0));
CREATE TABLE IF NOT EXISTS statement(day TEXT PRIMARY KEY, balance INTEGER NOT NULL, created TEXT DEFAULT CURRENT_TIMESTAMP);
CREATE TABLE IF NOT EXISTS cleared(ref TEXT PRIMARY KEY REFERENCES voucher, statement TEXT NOT NULL REFERENCES statement);
CREATE TABLE IF NOT EXISTS period_close(day TEXT PRIMARY KEY, created TEXT DEFAULT CURRENT_TIMESTAMP);
CREATE TRIGGER IF NOT EXISTS lock_voucher BEFORE INSERT ON voucher
WHEN NEW.day <= (SELECT max(day) FROM period_close)
BEGIN SELECT RAISE(ABORT,'Period is closed'); END;
CREATE TRIGGER IF NOT EXISTS lock_stock BEFORE INSERT ON movement
WHEN NEW.day <= (SELECT max(day) FROM period_close)
BEGIN SELECT RAISE(ABORT,'Period is closed'); END;
CREATE TRIGGER IF NOT EXISTS lock_bank BEFORE INSERT ON voucher_line
WHEN NEW.account='1000' AND (SELECT day FROM voucher WHERE ref=NEW.ref) <= (SELECT max(day) FROM statement)
BEGIN SELECT RAISE(ABORT,'Cash is reconciled through this date'); END;
