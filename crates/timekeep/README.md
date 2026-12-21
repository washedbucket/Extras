# chrono (own)

Our own dates and times, replacing the `chrono` crate. No dependencies.

## Mirrored API
- `Utc`, `Local`, `FixedOffset`, `TimeZone`, `Offset`, `LocalResult`/`MappedLocalTime`
- `DateTime<Tz>`: `now`, `from_timestamp*`, `timestamp*`, `parse_from_str`, `parse_from_rfc3339`, `parse_from_rfc2822`,
  `to_rfc3339(_opts)`, `to_rfc2822`, `format`, `with_timezone`, `fixed_offset`, `date_naive`, `naive_utc/local`,
  `signed_duration_since`, checked ops, `Days`/`Months` arithmetic, `SecondsFormat`
- `NaiveDate`, `NaiveTime`, `NaiveDateTime` with `parse_from_str`, `format`, `and_utc`, `and_local_timezone`
- `TimeDelta` (alias `Duration`), `Weekday`, `Month`, `IsoWeek`, `Datelike`, `Timelike`
- strftime: `%Y %C %y %m %b %B %h %d %e %a %A %w %u %j %U %W %G %g %V %D %x %F %v %H %k %I %l %P %p %M %S %f %.f %.3f
  %.6f %.9f %R %T %X %r %c %z %:z %::z %#z %Z %s %t %n %%` with `-`, `_`, `0` padding flags

## Known gaps
- No serde impls yet (feature `serde` exists but is empty) until my own serde exists.
- No IANA zone database: `%Z` parsing reads a name but only resolves offsets; `Local` uses the system's current rules.
- No `Locale`, `format_with_items`, `StrftimeItems` or `DurationRound`.
