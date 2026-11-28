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

  if p_device_id is not null then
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
  end if;

  return jsonb_build_object(
    'ok', true,
    'ticket_number', v_ticket.ticket_number,
    'event_id', v_ticket.event_id,
    'nonce', p_qr_nonce
  );
end;
$$;

grant execute on function public.claim_ticket(uuid, uuid, bigint, uuid, text, jsonb) to authenticated, service_role;
