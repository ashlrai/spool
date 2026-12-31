-- Sign-in rows that sit beside the cloud schema. No vault file is stored.

create table if not exists oauth_states (
  state text primary key,
  verifier text not null,
  next text not null,
  expires_at bigint not null
);

create table if not exists login_codes (
  device_hash text primary key,
  user_code text not null unique,
  user_id text references users (user_id),
  status text not null,
  expires_at bigint not null
);

create table if not exists billing_customers (
  user_id text primary key references users (user_id),
  stripe_customer_id text,
  stripe_subscription_id text
);

-- The most that a month may cost on top of the plan, where the customer set it.
create table if not exists spend_caps (
  user_id text primary key references users (user_id),
  cents bigint not null
);

create table if not exists webhook_events (
  id text primary key,
  received_at bigint not null
);

-- When the last event happened that was saved for a subscription.
create table if not exists subscription_events (
  subscription_id text primary key,
  created_at bigint not null
);
-- Added later. Whether that was its end.
alter table subscription_events add column if not exists ended boolean not null default false;

create table if not exists rate_limits (
  bucket text not null,
  window_start bigint not null,
  count integer not null,
  primary key (bucket, window_start)
);

create table if not exists heartbeats (
  user_id text not null references users (user_id),
  factory_id text not null,
  beat_at bigint not null,
  primary key (user_id, factory_id)
);

create table if not exists checkpoints (
  user_id text not null references users (user_id),
  factory_id text not null,
  body text not null,
  primary key (user_id, factory_id)
);

-- Only the site reads these. A rule for others, as in schema.sql, would let somebody in.
alter table oauth_states enable row level security;
alter table login_codes enable row level security;
alter table billing_customers enable row level security;
alter table spend_caps enable row level security;
alter table webhook_events enable row level security;
alter table subscription_events enable row level security;
alter table rate_limits enable row level security;
alter table heartbeats enable row level security;
alter table checkpoints enable row level security;
