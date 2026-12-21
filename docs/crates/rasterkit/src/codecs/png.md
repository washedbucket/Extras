# png.rs

PNG reader and writer.

## Writing

Rows are filtered on all processor threads. Each row takes the better of the Sub and Up filters, judged by the
smallest sum of absolute values, and the result is compressed at deflate level 1.

## Reading

Eight-bit images without interlacing, palette or transparency are unfiltered directly into the image buffer.
