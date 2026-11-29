-- The reading outcome of a Beleg is looked up on every capture of it (reading::stored_flags,
-- reading::flag_hold): an index on the Beleg of that Event type instead of a scan of all Events.
create index event_reading_outcome_beleg on event (mandant_id, (payload->>'beleg_id'), seq)
  where type = 'beleg.reading_outcome';
