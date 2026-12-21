# more.rs

QOI, TGA, PNM, farbfeld, ICO and baseline TIFF, read and written. Readers check sizes against a limit of 2^26 pixels and against the data before they allocate. TIFF reads 8 bit gray, RGB and RGBA, uncompressed or PackBits, and writes uncompressed RGBA. ICO reads the largest entry (PNG or 24/32 bit bitmap) and writes one PNG entry.
