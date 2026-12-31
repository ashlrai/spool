-- Cloud rows for one signed-in user. No vault file and no queue body is stored.
-- The API never returns another user's row.

create table users (
  user_id text primary key,
  github_id bigint not null unique,
  login text not null,
  name text
);

create table sessions (
  user_id text not null references users (user_id),
  session_hash text primary key,
  expires_at bigint not null
);

create table entitlements (
  user_id text primary key references users (user_id),
  plan text not null default '',
  status text not null,
  until_at bigint not null default 0,
  interval text not null default ''
);

create table devices (
  user_id text not null references users (user_id),
  installation_id text not null,
  token_hash text not null,
  primary key (user_id, installation_id)
);

create table factories (
  user_id text not null references users (user_id),
  factory_id text not null,
  pool_sha256 text not null,
  primary key (user_id, factory_id)
);

create table leases (
  user_id text not null references users (user_id),
  factory_id text not null,
  holder text not null,
  epoch bigint not null,
  primary key (user_id, factory_id)
);

create table meters (
  user_id text not null references users (user_id),
  meter text not null,
  period text not null,
  sequence bigint not null,
  units bigint not null,
  primary key (user_id, meter, period, sequence)
);

create table grants (
  user_id text not null references users (user_id),
  grant_id text not null,
  ciphertext text not null,
  scope text not null,
  primary key (user_id, grant_id)
);

-- Added later. What the person calls it, which the scope does not say.
alter table grants add column if not exists name text;
-- And how many seats are paid for. 0 is a number that Stripe has not said yet.
alter table entitlements add column if not exists seats bigint not null default 0;

alter table users enable row level security;
alter table sessions enable row level security;
alter table entitlements enable row level security;
alter table devices enable row level security;
alter table factories enable row level security;
alter table leases enable row level security;
alter table meters enable row level security;
alter table grants enable row level security;

create policy users_own on users using (user_id = current_setting('request.jwt.claim.sub', true));
create policy sessions_own on sessions using (user_id = current_setting('request.jwt.claim.sub', true));
create policy entitlements_own on entitlements using (user_id = current_setting('request.jwt.claim.sub', true));
create policy devices_own on devices using (user_id = current_setting('request.jwt.claim.sub', true));
create policy factories_own on factories using (user_id = current_setting('request.jwt.claim.sub', true));
create policy leases_own on leases using (user_id = current_setting('request.jwt.claim.sub', true));
create policy meters_own on meters using (user_id = current_setting('request.jwt.claim.sub', true));
create policy grants_own on grants using (user_id = current_setting('request.jwt.claim.sub', true));
