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

create table if not exists webhook_events (
  id text primary key,
  received_at bigint not null
);

create table if not exists rate_limits (
  bucket text not null,
  window_start bigint not null,
  count integer not null,
  primary key (bucket, window_start)
);
