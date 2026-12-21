# parse.rs

Block parser. It splits the document into blocks, collects link reference definitions, then turns the blocks into
events.

## Parallel inline parsing

Documents of 64 KiB and more with enough blocks have their blocks divided among the processor's threads, because
inline parsing of one block does not depend on another. The result is one list of events per thread, and the parser
iterates over the lists in order without copying them into one.
