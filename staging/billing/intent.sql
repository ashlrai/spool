-- INACTIVE synthetic test schema only. Apply in a separate disposable schema
-- after the original V4 migrations. Installer owns tables; principal nonowner,
-- non-bypass; explicit grants/policies reviewed separately. No public migration.
CREATE TABLE review_intent (
 account text NOT NULL CHECK (account ~ '^acct_fixture_[a-zA-Z0-9_-]+$'),
 owner text NOT NULL REFERENCES users(user_id),
 customer text NOT NULL,
 request text NOT NULL UNIQUE,
 reference text NOT NULL UNIQUE CHECK(reference ~ '^intent_[a-f0-9]{48}$'),
 idem text NOT NULL UNIQUE,
 accepted bigint NOT NULL CHECK(accepted>0),
 digest text NOT NULL CHECK(digest ~ '^[a-f0-9]{64}$'),
 terms text NOT NULL,
 body_sha text NOT NULL CHECK(body_sha ~ '^[a-f0-9]{64}$'),
 PRIMARY KEY(account,owner,customer),
 UNIQUE(owner), UNIQUE(customer),
 UNIQUE(account,owner,customer,request,reference,digest)
);
ALTER TABLE review_offer ADD UNIQUE(owner,customer,request,session,digest);
CREATE TABLE review_intent_binding (
 account text NOT NULL,
 owner text NOT NULL,
 customer text NOT NULL,
 session text NOT NULL UNIQUE CHECK(session ~ '^cs_test_fixture_[a-zA-Z0-9_-]+$'),
 request text NOT NULL UNIQUE,
 reference text NOT NULL UNIQUE,
 digest text NOT NULL,
 binding_sha text NOT NULL CHECK(binding_sha ~ '^[a-f0-9]{64}$'),
 PRIMARY KEY(account,owner,customer),
 UNIQUE(account,owner,customer,session,reference,digest),
 FOREIGN KEY(account,owner,customer,request,reference,digest)
   REFERENCES review_intent(account,owner,customer,request,reference,digest),
 FOREIGN KEY(owner,customer,request,session,digest)
   REFERENCES review_offer(owner,customer,request,session,digest)
);
ALTER TABLE review_receipt ADD UNIQUE(owner,invoice,digest);
CREATE TABLE review_intent_receipt (
 account text NOT NULL,
 owner text NOT NULL,
 customer text NOT NULL,
 session text NOT NULL,
 reference text NOT NULL,
 digest text NOT NULL,
 invoice text PRIMARY KEY,
 FOREIGN KEY(account,owner,customer,session,reference,digest)
   REFERENCES review_intent_binding(account,owner,customer,session,reference,digest),
 FOREIGN KEY(owner,invoice,digest) REFERENCES review_receipt(owner,invoice,digest)
);
DO $$
DECLARE rel text;
BEGIN
 FOREACH rel IN ARRAY ARRAY['review_intent','review_intent_binding','review_intent_receipt'] LOOP
   EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY',rel);
   EXECUTE format('ALTER TABLE %I FORCE ROW LEVEL SECURITY',rel);
   EXECUTE format('CREATE TRIGGER review_no_rewrite BEFORE UPDATE OR DELETE OR TRUNCATE ON %I FOR EACH STATEMENT EXECUTE FUNCTION review_immutable()',rel);
 END LOOP;
END $$;
