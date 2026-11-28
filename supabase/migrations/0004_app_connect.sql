-- 0004: datos de evento que consume la app Flutter, anuncios y auditoría de rifas.

alter table public.events
  add column if not exists description text,
  add column if not exists category text,
  add column if not exists tier_name text,
  add column if not exists banner_url text,
  add column if not exists featured boolean not null default false,
  add column if not exists qr_ttl_seconds integer not null default 30 check (qr_ttl_seconds between 5 and 300);

create table if not exists public.announcements (
  id uuid primary key default gen_random_uuid(),
  event_id uuid not null references public.events(id) on delete cascade,
  author_id uuid references public.profiles(id) on delete set null,
  title text not null,
  content text not null,
  is_poap boolean not null default false,
  recipient_count integer not null default 0 check (recipient_count >= 0),
  created_at timestamptz not null default now()
);

create table if not exists public.raffle_draws (
  id uuid primary key default gen_random_uuid(),
  event_id uuid not null references public.events(id) on delete cascade,
  ticket_id uuid not null references public.tickets(id) on delete cascade,
  winner_wallet text not null,
  pool_size integer not null check (pool_size > 0),
  seed text not null,
  created_by uuid references public.profiles(id) on delete set null,
  created_at timestamptz not null default now()
);

create index if not exists announcements_event_idx on public.announcements (event_id, created_at desc);
create index if not exists raffle_draws_event_idx on public.raffle_draws (event_id, created_at desc);

alter table public.announcements enable row level security;
alter table public.raffle_draws enable row level security;

create policy announcements_organizer_select on public.announcements
  for select to authenticated
  using (
    public.is_admin() or exists (
      select 1 from public.events
      where events.id = announcements.event_id and events.organizer_id = auth.uid()
    )
  );

create policy raffle_draws_organizer_select on public.raffle_draws
  for select to authenticated
  using (
    public.is_admin() or exists (
      select 1 from public.events
      where events.id = raffle_draws.event_id and events.organizer_id = auth.uid()
    )
  );

grant select on public.announcements, public.raffle_draws to authenticated;
