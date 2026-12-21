# parser.rs

## Paths and hosts

`parse_path` builds the path in one string and removes dot segments in place. Plain ASCII host names skip the IDNA mapping.
