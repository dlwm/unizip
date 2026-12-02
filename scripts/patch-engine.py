"""Apply the small UniZip patches to a private libarchive source copy."""
import pathlib
import sys

root = pathlib.Path(sys.argv[1]) / "libarchive"


def update(filename, changes):
    path = root / filename
    text = path.read_text()
    for before, after in changes:
        if after in text:
            continue
        if text.count(before) != 1:
            raise SystemExit(f"Unexpected upstream source in {filename}")
        text = text.replace(before, after, 1)
    path.write_text(text)


update("archive_read_support_filter_gzip.c", [
    ("\t/* XXX TODO: Verify the length and CRC. */", """\tif (archive_le32dec(p) != (uint32_t)gzip->crc ||
	    archive_le32dec(p + 4) != (uint32_t)gzip->stream.total_out) {
		archive_set_error(&f->archive->archive,
		    ARCHIVE_ERRNO_MISC, "Gzip CRC or uncompressed length mismatch");
		return (ARCHIVE_FATAL);
	}"""),
    ("\t\tret = inflate(&(gzip->stream), 0);\n", """\t\tunsigned char *next_out = gzip->stream.next_out;
		ret = inflate(&(gzip->stream), 0);
		gzip->crc = __archive_crc32(gzip->crc, next_out,
		    (size_t)(gzip->stream.next_out - next_out));
"""),
])

update("archive_read_support_format_xar.c", [
    ("xmlReaderForIO(xml2_read_cb, xml2_close_cb, a, NULL, NULL, 0)",
     "xmlReaderForIO(xml2_read_cb, xml2_close_cb, a, NULL, NULL, XML_PARSE_NONET)"),
])

# The Windows DLL can use a separate CRT from the Rust executable. UniZip
# passes UTF-8 at this boundary and still uses the OEM code page for unmarked
# legacy archive names when no explicit header encoding was selected.
update("archive_string.c", [
    ("""/*
 * Return ANSI Code Page of current locale set by setlocale().
 */
static unsigned
get_current_codepage(void)
{
	char *locale, *p;
	unsigned cp;

	locale = setlocale(LC_CTYPE, NULL);
	if (locale == NULL)
		return (GetACP());
	if (locale[0] == 'C' && locale[1] == '\\0')
		return (CP_C_LOCALE);
	p = strrchr(locale, '.');
	if (p == NULL)
		return (GetACP());
	if ((strcmp(p+1, "utf8") == 0) || (strcmp(p+1, "UTF-8") == 0))
		return CP_UTF8;
	cp = my_atoi(p+1);
	if ((int)cp <= 0)
		return (GetACP());
	return (cp);
}""", """/*
 * The UniZip Windows DLL uses UTF-8 for its multibyte API.
 */
static unsigned
get_current_codepage(void)
{
	return (CP_UTF8);
}"""),
    ("""	if (locale == NULL)
		return (GetOEMCP());
	if (locale[0] == 'C' && locale[1] == '\\0')
		return (CP_C_LOCALE);

	p = strrchr(locale, '.');""",
     """	if (locale == NULL)
		return (GetOEMCP());

	p = strrchr(locale, '.');"""),
])

# Match the application limits before the reader allocates archive metadata.
update("archive_read_support_format_7zip.c", [
    ("#define UMAX_ENTRY\tARCHIVE_LITERAL_LL(100000000)",
     "#define UMAX_ENTRY\tARCHIVE_LITERAL_LL(100000)"),
    ("\tif (next_header_size < 0) {", "\tif (next_header_size < 0 || next_header_size > 64 * 1024 * 1024) {"),
    ("""\t\t\t\tr = seek_pack(a);
			}
		}
		/* Clean up StreamsInfo. */""", """\t\t\t\tif (zip->header_bytes_remaining > 64 * 1024 * 1024)
					r = -1;
				else
					r = seek_pack(a);
			}
		}
		/* Clean up StreamsInfo. */"""),
])

update("archive_version_details.c", [
    ("\t\tarchive_strcat(&str, ARCHIVE_VERSION_STRING);",
     "\t\tarchive_strcat(&str, ARCHIVE_VERSION_STRING \" unizip-policy/1\");"),
])
