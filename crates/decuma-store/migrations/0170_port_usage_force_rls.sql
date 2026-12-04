-- port_usage had row-level security enabled but not forced, unlike every other table with a policy.
alter table port_usage force row level security;
