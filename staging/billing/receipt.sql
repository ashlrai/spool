-- LOCAL REVIEW ONLY. Run in one PostgreSQL transaction after the two public
-- schema files. No grants, no changes to existing relations, no assumed backfill.
-- One fixed acceptance per user. All new data is private to the service owner.
CREATE TABLE IF NOT EXISTS review_offer (
  owner text PRIMARY KEY REFERENCES users(user_id),
  customer text UNIQUE NOT NULL,
  request text NOT NULL,
  session text UNIQUE NOT NULL,
  accepted bigint NOT NULL CHECK (accepted > 0),
  terms text NOT NULL,
  digest text UNIQUE NOT NULL CHECK (digest ~ '^[0-9a-f]{64}$'),
  mode text NOT NULL CHECK (mode IN ('standard','managed')),
  subtotal bigint NOT NULL CHECK (subtotal > 0),
  UNIQUE (owner,digest,subtotal),
  CHECK (((terms::jsonb->>'digest') = digest
    AND (terms::jsonb->>'version') IN ('1','2')
    AND (terms::jsonb->>'currency') = 'usd'
    AND (terms::jsonb->>'interval') IN ('month','year')
    AND (terms::jsonb->>'price') ~ '^price_fixture_'
    AND (terms::jsonb->>'unit')::bigint * (terms::jsonb->>'seats')::bigint = subtotal
    AND ((terms::jsonb->>'plan' = 'team' AND (terms::jsonb->>'seats')::int BETWEEN 2 AND 1000)
      OR (terms::jsonb->>'plan' = 'pro' AND (terms::jsonb->>'seats')::int = 1))
    AND COALESCE(terms::jsonb->>'mode','standard') = mode
    AND (mode <> 'managed' OR (terms::jsonb->>'plan' = 'team' AND terms::jsonb->>'seats' = '2'
      AND terms::jsonb->>'interval' = 'month' AND subtotal = 7800))) IS TRUE)
);

CREATE TABLE IF NOT EXISTS review_seen (
  event text PRIMARY KEY REFERENCES webhook_events(id),
  fingerprint text NOT NULL CHECK (fingerprint ~ '^[0-9a-f]{64}$'),
  livemode boolean NOT NULL CHECK (livemode = false),
  decision text NOT NULL
);
CREATE TABLE IF NOT EXISTS review_paid (
  owner text PRIMARY KEY REFERENCES review_offer(owner),
  sub text UNIQUE NOT NULL,
  initial_invoice text UNIQUE,
  subtotal bigint NOT NULL CHECK (subtotal > 0),
  tax bigint NOT NULL CHECK (tax >= 0),
  total bigint NOT NULL CHECK (total = subtotal + tax),
  event text NOT NULL UNIQUE REFERENCES review_seen(event) DEFERRABLE INITIALLY DEFERRED,
  UNIQUE (owner,sub,subtotal,tax,total)
);
CREATE TABLE IF NOT EXISTS review_evidence (
  owner text NOT NULL REFERENCES review_offer(owner),
  sub text NOT NULL,
  kind text NOT NULL CHECK (kind IN ('invoice','subscription')),
  start bigint NOT NULL CHECK (start > 0),
  finish bigint NOT NULL CHECK (finish > start),
  item text NOT NULL,
  invoice text UNIQUE,
  linked_invoice text,
  subtotal bigint, tax bigint, total bigint,
  at bigint NOT NULL CHECK (at >= start),
  event text NOT NULL UNIQUE REFERENCES review_seen(event) DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (owner,sub,kind,start),
  UNIQUE (owner,sub,start,finish,item,kind),
  UNIQUE (owner,sub,start,finish,item,invoice,subtotal,tax,total),
  CHECK ((kind = 'invoice' AND invoice IS NOT NULL AND linked_invoice IS NULL
          AND subtotal > 0 AND tax >= 0 AND total = subtotal + tax
          AND subtotal IS NOT NULL AND tax IS NOT NULL AND total IS NOT NULL)
     OR (kind = 'subscription' AND invoice IS NULL AND subtotal IS NULL AND tax IS NULL AND total IS NULL))
);
CREATE TABLE IF NOT EXISTS review_receipt (
  invoice text PRIMARY KEY,
  test_only boolean NOT NULL DEFAULT true CHECK (test_only),
  subscription_kind text NOT NULL DEFAULT 'subscription' CHECK (subscription_kind = 'subscription'),
  owner text NOT NULL,
  sub text NOT NULL,
  start bigint NOT NULL CHECK (start > 0),
  finish bigint NOT NULL CHECK (finish > start),
  item text NOT NULL,
  digest text NOT NULL,
  subtotal bigint NOT NULL CHECK (subtotal > 0),
  tax bigint NOT NULL CHECK (tax >= 0),
  total bigint NOT NULL CHECK (total = subtotal + tax),
  UNIQUE (owner,start),
  UNIQUE (owner,invoice),
  -- Guard even a mistaken service-side join. All four facts must agree on the
  -- same owner, accepted price, paid subscription, line, interval and amounts.
  FOREIGN KEY (owner,digest,subtotal) REFERENCES review_offer(owner,digest,subtotal),
  FOREIGN KEY (owner,sub,subtotal,tax,total) REFERENCES review_paid(owner,sub,subtotal,tax,total),
  FOREIGN KEY (owner,sub,start,finish,item,subscription_kind)
    REFERENCES review_evidence(owner,sub,start,finish,item,kind),
  FOREIGN KEY (owner,sub,start,finish,item,invoice,subtotal,tax,total)
    REFERENCES review_evidence(owner,sub,start,finish,item,invoice,subtotal,tax,total)
);
CREATE TABLE IF NOT EXISTS review_closed (
  owner text NOT NULL REFERENCES review_offer(owner),
  sub text NOT NULL,
  at bigint NOT NULL CHECK (at > 0),
  event text NOT NULL UNIQUE REFERENCES review_seen(event) DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (owner,sub)
);
-- Keep all six behind default-deny RLS, like billing_customers and webhook_events.
-- Account holders see only their scoped account projection and existing RLS rows.
CREATE OR REPLACE FUNCTION review_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
  RAISE EXCEPTION 'immutable review evidence';
END $$;
DO $$
DECLARE rel text;
BEGIN
  FOREACH rel IN ARRAY ARRAY['review_offer','review_seen','review_paid','review_evidence',
                             'review_receipt','review_closed'] LOOP
    EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', rel);
    EXECUTE format('CREATE OR REPLACE TRIGGER review_no_rewrite BEFORE UPDATE OR DELETE OR TRUNCATE
      ON %I FOR EACH STATEMENT EXECUTE FUNCTION review_immutable()', rel);
  END LOOP;
END $$;
