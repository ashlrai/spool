-- Private disposable fixture only, executed as NOLOGIN schema owner.
-- @ROLE@ is substituted only for two launcher-pinned synthetic roles.
-- No broad USING(true); no customer data, no production migration.
DROP POLICY entitlements_own ON entitlements;
ALTER TABLE entitlements FORCE ROW LEVEL SECURITY;
CREATE POLICY fixture_entitlements ON entitlements TO @ROLE@
 USING(user_id='pair') WITH CHECK(user_id='pair');
ALTER TABLE billing_customers FORCE ROW LEVEL SECURITY;
CREATE POLICY fixture_billing ON billing_customers TO @ROLE@
 USING(user_id='pair' AND stripe_customer_id='cus_pair' AND
   (stripe_subscription_id IS NULL OR stripe_subscription_id='sub_pair'))
 WITH CHECK(user_id='pair' AND stripe_customer_id='cus_pair' AND
   (stripe_subscription_id IS NULL OR stripe_subscription_id='sub_pair'));
ALTER TABLE subscription_events FORCE ROW LEVEL SECURITY;
CREATE POLICY fixture_subscription ON subscription_events TO @ROLE@
 USING(subscription_id='sub_pair') WITH CHECK(subscription_id='sub_pair');
ALTER TABLE webhook_events FORCE ROW LEVEL SECURITY;
CREATE POLICY fixture_event ON webhook_events TO @ROLE@
 USING(id IN ('evt_fixture_invoice','evt_fixture_checkout','evt_fixture_subscription','evt_fixture_closed','evt_fixture_transport_rollback'))
 WITH CHECK(id IN ('evt_fixture_invoice','evt_fixture_checkout','evt_fixture_subscription','evt_fixture_closed','evt_fixture_transport_rollback'));
ALTER TABLE review_seen FORCE ROW LEVEL SECURITY;
CREATE POLICY fixture_seen ON review_seen TO @ROLE@
 USING(event IN ('evt_fixture_invoice','evt_fixture_checkout','evt_fixture_subscription','evt_fixture_closed','evt_fixture_transport_rollback') AND livemode=false)
 WITH CHECK(event IN ('evt_fixture_invoice','evt_fixture_checkout','evt_fixture_subscription','evt_fixture_closed','evt_fixture_transport_rollback') AND livemode=false);
ALTER TABLE review_offer FORCE ROW LEVEL SECURITY;
CREATE POLICY fixture_offer ON review_offer TO @ROLE@
 USING(owner='pair' AND customer='cus_pair' AND mode='managed')
 WITH CHECK(owner='pair' AND customer='cus_pair' AND mode='managed');
ALTER TABLE review_paid FORCE ROW LEVEL SECURITY;
CREATE POLICY fixture_paid ON review_paid TO @ROLE@
 USING(owner='pair' AND sub='sub_pair') WITH CHECK(owner='pair' AND sub='sub_pair');
ALTER TABLE review_evidence FORCE ROW LEVEL SECURITY;
CREATE POLICY fixture_evidence ON review_evidence TO @ROLE@
 USING(owner='pair' AND sub='sub_pair') WITH CHECK(owner='pair' AND sub='sub_pair');
ALTER TABLE review_receipt FORCE ROW LEVEL SECURITY;
CREATE POLICY fixture_receipt ON review_receipt TO @ROLE@
 USING(owner='pair' AND sub='sub_pair' AND test_only) WITH CHECK(owner='pair' AND sub='sub_pair' AND test_only);
ALTER TABLE review_closed FORCE ROW LEVEL SECURITY;
CREATE POLICY fixture_closed ON review_closed TO @ROLE@
 USING(owner='pair' AND sub='sub_pair') WITH CHECK(owner='pair' AND sub='sub_pair');
CREATE POLICY fixture_intent ON review_intent TO @ROLE@
 USING(account='acct_fixture_v4_scoped' AND owner='pair' AND customer='cus_pair')
 WITH CHECK(account='acct_fixture_v4_scoped' AND owner='pair' AND customer='cus_pair');
CREATE POLICY fixture_binding ON review_intent_binding TO @ROLE@
 USING(account='acct_fixture_v4_scoped' AND owner='pair' AND customer='cus_pair')
 WITH CHECK(account='acct_fixture_v4_scoped' AND owner='pair' AND customer='cus_pair');
CREATE POLICY fixture_intent_receipt ON review_intent_receipt TO @ROLE@
 USING(account='acct_fixture_v4_scoped' AND owner='pair' AND customer='cus_pair')
 WITH CHECK(account='acct_fixture_v4_scoped' AND owner='pair' AND customer='cus_pair');
-- No access to users, sessions, meters, caps, devices, grants, review_meter.
-- Existing store SELECT * and ON CONFLICT update precisely these columns.
GRANT SELECT, INSERT ON entitlements,billing_customers,subscription_events,webhook_events,
 review_offer,review_seen,review_paid,review_evidence,review_receipt,review_closed,
 review_intent,review_intent_binding,review_intent_receipt TO @ROLE@;
GRANT UPDATE(plan,status,until_at,interval,seats) ON entitlements TO @ROLE@;
GRANT UPDATE(stripe_customer_id,stripe_subscription_id) ON billing_customers TO @ROLE@;
GRANT UPDATE(created_at,ended) ON subscription_events TO @ROLE@;
-- PostgreSQL SELECT ... FOR UPDATE needs UPDATE on at least one column.
-- Immutable BEFORE UPDATE/DELETE/TRUNCATE statement trigger remains enforced.
GRANT UPDATE(owner) ON review_offer,review_intent TO @ROLE@;
