-- The codes that hold a case for the person after its reading (no case.ready): a gating check or
-- flag, an invoice check of the capture, a reading question; null when nothing holds it.
alter table vorgang add column held jsonb;

-- The E-Rechnung status of a Beleg read from a structured file is an Event, read back by beleg.get.
create index event_e_invoice_beleg on event (mandant_id, (payload->>'beleg_id'), seq)
  where type = 'beleg.e_invoice';
