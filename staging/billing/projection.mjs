// Exact two projection methods from reviewed V5c transaction store.
// Only an injected transaction-scoped query; no schema creation or other APIs.
export function transactionProjection(query) {
  const one = async (text, params) => (await query(text, params))[0] ?? null
  return Object.freeze({
    async entitlement(userId) {
      const row = await one('SELECT * FROM entitlements WHERE user_id = $1', [userId])
      const pay = await one('SELECT * FROM billing_customers WHERE user_id = $1', [userId])
      return row || pay ? { user_id: userId, plan: '', status: 'none', ...row, ...pay } : null
    },
    /** Nothing changes if something later about the same subscription is saved already, or its end. `at` says
     * when it happened, `ended` that this is the end. One statement, so of two that come at once the later one counts. */
    saveEntitlement: row => query(
      `WITH turn AS (
         INSERT INTO subscription_events (subscription_id, created_at, ended) VALUES ($1, $2, $12)
         ON CONFLICT (subscription_id) DO UPDATE SET created_at = GREATEST(subscription_events.created_at, EXCLUDED.created_at), ended = EXCLUDED.ended
           WHERE EXCLUDED.ended OR NOT subscription_events.ended AND ($3 OR subscription_events.created_at <= EXCLUDED.created_at)
         RETURNING subscription_id
       ), bought AS (
         INSERT INTO entitlements (user_id, plan, status, until_at, interval, seats)
         SELECT $4, $5, $6, $7::bigint, $8, $11::bigint FROM turn
         ON CONFLICT (user_id) DO UPDATE SET plan = EXCLUDED.plan, status = EXCLUDED.status,
           until_at = EXCLUDED.until_at, interval = EXCLUDED.interval, seats = EXCLUDED.seats
       )
       INSERT INTO billing_customers (user_id, stripe_customer_id, stripe_subscription_id)
       SELECT $4, $9, $10 FROM turn
       ON CONFLICT (user_id) DO UPDATE SET stripe_customer_id = EXCLUDED.stripe_customer_id,
         stripe_subscription_id = EXCLUDED.stripe_subscription_id`,
      [
        row.stripe_subscription_id ?? '', row.at ?? 0, row.at === undefined,
        row.user_id, row.plan, row.status, row.until_at ?? 0, row.interval ?? '',
        row.stripe_customer_id ?? null, row.stripe_subscription_id ?? null, row.seats ?? 0, row.ended ?? false,
      ],
    ),
  })
}
