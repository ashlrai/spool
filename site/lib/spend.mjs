/** The most that a month may cost on top of the plan, for the lease that keeps to it and the pages that show it. */

/** In cents: what the customer set, or else what the plan has by itself. Null where a contract sets it. */
export function spendCap(plan, seats, own) {
  if (plan.id === 'enterprise') return null
  return own ?? (plan.id === 'payg' ? 50 : 100) * seats * 100
}

/** Whether nothing more may start. With a limit of 0 that is so once the next unit costs something. */
export const reached = (cap, overage, nextCosts) => overage >= cap && (cap > 0 || nextCosts)
