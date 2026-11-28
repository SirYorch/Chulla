alter table public.tickets
  add column if not exists mint_nonce bigint,
  add column if not exists mint_tx_signature text,
  add column if not exists asset_id_source text not null default 'time';

create unique index if not exists tickets_event_mint_nonce_idx
  on public.tickets (event_id, mint_nonce)
  where mint_nonce is not null;

with ranked as (
  select id, row_number() over (order by created_at, id) - 1 as idx
  from public.tickets
  where mint_nonce is null
)
update public.tickets t
set
  mint_nonce = ranked.idx,
  asset_id_source = case when t.asset_id is null then 'mock' else 'time' end
from ranked
where t.id = ranked.id;

create table if not exists public.scanner_checkins (
  id uuid primary key default gen_random_uuid(),
  device_id uuid not null references public.scanner_devices(id) on delete cascade,
  event_id uuid not null references public.events(id) on delete cascade,
  ticket_id uuid not null references public.tickets(id) on delete cascade,
  qr_nonce bigint not null,
  client_ts bigint not null,
  snapshot_version text,
  result text not null default 'ok',
  metadata jsonb not null default '{}'::jsonb,
  created_at timestamptz not null default now(),
  unique (device_id, ticket_id, qr_nonce)
);

alter table public.scanner_checkins enable row level security;

create policy scanner_checkins_admin_select on public.scanner_checkins
  for select to authenticated
  using (public.is_admin());

grant select on public.scanner_checkins to authenticated;

create or replace function public.issue_ticket(
  p_event_id uuid,
  p_owner_id uuid,
  p_owner_wallet text,
  p_payment_id uuid,
  p_idempotency_key text,
  p_ticket_number text,
  p_price_cents integer,
  p_currency text
) returns jsonb
language plpgsql
security definer
set search_path = public, pg_temp
as $$
declare
  v_event public.events%rowtype;
  v_payment public.payments%rowtype;
  v_ticket public.tickets%rowtype;
begin
  insert into public.payments (
    provider, idempotency_key, amount_cents, currency, status
  ) values (
    'chulla', p_idempotency_key, p_price_cents, p_currency, 'pending'
  )
  on conflict (idempotency_key) do nothing
  returning * into v_payment;

  if v_payment.id is null then
    select * into v_payment
    from public.payments
    where idempotency_key = p_idempotency_key;

    select * into v_ticket
    from public.tickets
    where payment_id = v_payment.id
    order by created_at
    limit 1;

    if v_ticket.id is not null then
      return jsonb_build_object('ticket', to_jsonb(v_ticket), 'payment', to_jsonb(v_payment));
    end if;
  end if;

  select * into v_event from public.events where id = p_event_id for update;

  if not found then
    raise exception 'event not found' using errcode = 'P0002';
  end if;

  if v_event.status not in ('on_sale', 'active') then
    raise exception 'event is not on sale' using errcode = '22023';
  end if;

  if v_event.tickets_total >= v_event.capacity then
    raise exception 'event is sold out' using errcode = 'P0001';
  end if;

  if v_payment.amount_cents <> p_price_cents or v_payment.currency <> p_currency then
    raise exception 'payment amount or currency mismatch' using errcode = '22023';
  end if;

  insert into public.tickets (
    ticket_number,
    event_id,
    owner_id,
    owner_wallet,
    state,
    price_cents,
    currency,
    payment_id,
    mint_nonce,
    asset_id_source
  ) values (
    p_ticket_number,
    p_event_id,
    p_owner_id,
    p_owner_wallet,
    'issued',
    p_price_cents,
    p_currency,
    v_payment.id,
    v_event.tickets_total,
    'pending'
  )
  returning * into v_ticket;

  update public.events
  set tickets_total = v_event.tickets_total + 1, updated_at = now()
  where id = p_event_id;

  insert into public.audit_logs (
    event_id, ticket_id, actor_id, action, result, metadata
  ) values (
    p_event_id, v_ticket.id, p_owner_id, 'checkout', 'ok',
    jsonb_build_object('idempotency_key', p_idempotency_key, 'mint_nonce', v_ticket.mint_nonce)
  );

  return jsonb_build_object('ticket', to_jsonb(v_ticket), 'payment', to_jsonb(v_payment));
end;
$$;

create or replace function public.claim_ticket(
  p_ticket_id uuid,
  p_event_id uuid,
  p_qr_nonce bigint,
  p_device_id uuid,
  p_snapshot_version text,
  p_metadata jsonb
) returns jsonb
language plpgsql
security definer
set search_path = public, pg_temp
as $$
declare
  v_ticket public.tickets%rowtype;
begin
  select * into v_ticket from public.tickets where id = p_ticket_id for update;

  if not found then
    raise exception 'ticket not found' using errcode = 'P0002';
  end if;

  if v_ticket.event_id <> p_event_id then
    raise exception 'qr event mismatch' using errcode = '22023';
  end if;

  if v_ticket.state <> 'valid' then
    raise exception 'ticket already used or cancelled' using errcode = 'P0001';
  end if;

  if v_ticket.qr_nonce is not null and p_qr_nonce <= v_ticket.qr_nonce then
    raise exception 'qr nonce already used' using errcode = 'P0001';
  end if;

  update public.tickets
  set
    state = 'used',
    used_at = now(),
    used_by_device = p_device_id,
    qr_nonce = p_qr_nonce,
    updated_at = now()
  where id = p_ticket_id
  returning * into v_ticket;

  insert into public.audit_logs (
    event_id, ticket_id, actor_id, device_id, action, result, metadata
  ) values (
    p_event_id, v_ticket.id, null, p_device_id, 'checkin', 'ok',
    coalesce(p_metadata, '{}'::jsonb) || jsonb_build_object('snapshot_version', p_snapshot_version)
  );

  insert into public.scanner_checkins (
    device_id, event_id, ticket_id, qr_nonce, client_ts, snapshot_version, metadata
  ) values (
    p_device_id,
    p_event_id,
    p_ticket_id,
    p_qr_nonce,
    coalesce((p_metadata ->> 'ts')::bigint, 0),
    p_snapshot_version,
    coalesce(p_metadata, '{}'::jsonb)
  );

  return jsonb_build_object(
    'ok', true,
    'ticket_number', v_ticket.ticket_number,
    'event_id', v_ticket.event_id,
    'nonce', p_qr_nonce
  );
end;
$$;

revoke all on function public.issue_ticket(uuid, uuid, text, uuid, text, text, integer, text) from public, anon;
revoke all on function public.claim_ticket(uuid, uuid, bigint, uuid, text, jsonb) from public, anon;

grant execute on function public.issue_ticket(uuid, uuid, text, uuid, text, text, integer, text) to authenticated, service_role;
grant execute on function public.claim_ticket(uuid, uuid, bigint, uuid, text, jsonb) to authenticated, service_role;
