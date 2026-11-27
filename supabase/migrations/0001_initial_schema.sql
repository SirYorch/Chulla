create type public.user_role as enum ('user', 'admin');
create type public.event_status as enum ('draft', 'on_sale', 'active', 'completed', 'cancelled');
create type public.ticket_state as enum ('issued', 'valid', 'used', 'cancelled', 'expired');
create type public.payment_status as enum ('pending', 'paid', 'failed', 'refunded');

create or replace function public.set_updated_at()
returns trigger
language plpgsql
as $$
begin
  new.updated_at = now();
  return new;
end;
$$;

create table public.profiles (
  id uuid primary key references auth.users(id) on delete cascade,
  email text not null unique,
  role public.user_role not null default 'user',
  wallet_address text unique,
  display_name text,
  deleted_at timestamptz,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table public.events (
  id uuid primary key default gen_random_uuid(),
  name text not null,
  organizer_id uuid not null references public.profiles(id),
  venue text not null,
  timezone text not null,
  starts_at timestamptz not null,
  ends_at timestamptz not null,
  sale_starts_at timestamptz,
  sale_ends_at timestamptz,
  capacity integer not null check (capacity > 0),
  tickets_total integer not null default 0 check (tickets_total >= 0),
  price_cents integer not null check (price_cents >= 0),
  currency text not null default 'USD',
  status public.event_status not null default 'draft',
  refund_policy text,
  cancellation_reason text,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  constraint events_date_order check (ends_at > starts_at)
);

create table public.payments (
  id uuid primary key default gen_random_uuid(),
  provider text not null,
  external_id text,
  idempotency_key text not null unique,
  amount_cents integer not null check (amount_cents >= 0),
  currency text not null,
  status public.payment_status not null default 'pending',
  paid_at timestamptz,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table public.scanner_devices (
  id uuid primary key default gen_random_uuid(),
  event_id uuid not null references public.events(id) on delete cascade,
  label text not null,
  public_key text not null unique,
  assigned_at timestamptz not null default now(),
  last_seen_at timestamptz
);

create table public.tickets (
  id uuid primary key default gen_random_uuid(),
  ticket_number text not null,
  event_id uuid not null references public.events(id) on delete restrict,
  owner_id uuid references public.profiles(id) on delete set null,
  owner_wallet text not null,
  asset_id text unique,
  merkle_tree text,
  state public.ticket_state not null default 'issued',
  price_cents integer not null,
  currency text not null,
  expires_at timestamptz,
  issued_at timestamptz,
  used_at timestamptz,
  used_by_device uuid references public.scanner_devices(id) on delete set null,
  payment_id uuid references public.payments(id) on delete set null,
  qr_nonce bigint,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (event_id, ticket_number)
);

create table public.audit_logs (
  id bigint generated always as identity primary key,
  ticket_id uuid references public.tickets(id) on delete set null,
  event_id uuid not null references public.events(id) on delete cascade,
  actor_id uuid references public.profiles(id) on delete set null,
  device_id uuid references public.scanner_devices(id) on delete set null,
  action text not null,
  result text not null,
  metadata jsonb not null default '{}'::jsonb,
  created_at timestamptz not null default now()
);

create index tickets_event_id_idx on public.tickets (event_id);
create index tickets_owner_id_idx on public.tickets (owner_id);
create index tickets_state_idx on public.tickets (state);
create index payments_external_id_idx on public.payments (external_id);
create index audit_logs_event_created_idx on public.audit_logs (event_id, created_at desc);
create index events_organizer_idx on public.events (organizer_id);

create trigger profiles_set_updated_at before update on public.profiles
  for each row execute function public.set_updated_at();
create trigger events_set_updated_at before update on public.events
  for each row execute function public.set_updated_at();
create trigger payments_set_updated_at before update on public.payments
  for each row execute function public.set_updated_at();
create trigger tickets_set_updated_at before update on public.tickets
  for each row execute function public.set_updated_at();

create or replace function public.handle_new_user()
returns trigger
language plpgsql
security definer
set search_path = public
as $$
begin
  insert into public.profiles (id, email)
  values (new.id, new.email);
  return new;
end;
$$;

create trigger on_auth_user_created
  after insert on auth.users
  for each row execute function public.handle_new_user();

create or replace function public.is_admin()
returns boolean
language sql
security definer
set search_path = public
as $$
  select exists (
    select 1 from public.profiles
    where id = auth.uid() and role = 'admin'
  );
$$;

alter table public.profiles enable row level security;
alter table public.events enable row level security;
alter table public.payments enable row level security;
alter table public.scanner_devices enable row level security;
alter table public.tickets enable row level security;
alter table public.audit_logs enable row level security;

create policy profiles_select on public.profiles
  for select to authenticated
  using (id = auth.uid() or public.is_admin());

create policy profiles_update_own on public.profiles
  for update to authenticated
  using (id = auth.uid())
  with check (id = auth.uid());

create policy events_select on public.events
  for select to anon, authenticated
  using (true);

create policy events_admin_write on public.events
  for all to authenticated
  using (public.is_admin())
  with check (public.is_admin());

create policy tickets_select on public.tickets
  for select to authenticated
  using (owner_id = auth.uid() or public.is_admin());

create policy payments_select on public.payments
  for select to authenticated
  using (
    public.is_admin() or exists (
      select 1 from public.tickets
      where tickets.payment_id = payments.id and tickets.owner_id = auth.uid()
    )
  );

create policy scanner_devices_admin_write on public.scanner_devices
  for all to authenticated
  using (public.is_admin())
  with check (public.is_admin());

create policy audit_logs_admin_select on public.audit_logs
  for select to authenticated
  using (public.is_admin());

grant usage on schema public to anon, authenticated;
grant select on public.events to anon;
grant select, update on public.profiles to authenticated;
grant select on public.tickets, public.payments, public.scanner_devices, public.audit_logs to authenticated;
revoke update(role) on public.profiles from authenticated;
