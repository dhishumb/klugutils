"""Write tools/testpages/doc.pdf: a three-page PDF with a link, standard library only.

    python3 -I tools/testpages/make-pdf.py

The PDF viewer checks open it (served by serve.py; `?attach` sends it as an attachment).
Each page says `Ermine PDF page N`; page 3 also has the word `needle` to find and a link
to `/land/from-pdf`.
"""
import os

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "doc.pdf")
PAGES = 3


def main():
    objs = []  # object bodies, numbered from 1

    def add(body):
        objs.append(body)
        return len(objs)

    catalog = add(None)
    pages = add(None)
    font = add(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    kids = []
    for n in range(1, PAGES + 1):
        lines = [b"BT /F1 28 Tf 72 700 Td (Ermine PDF page %d) Tj ET" % n]
        for i in range(12):
            lines.append(b"BT /F1 12 Tf 72 %d Td (Line %d of page %d.) Tj ET"
                         % (650 - 40 * i, i + 1, n))
        annots = b""
        if n == PAGES:
            lines.append(b"BT /F1 16 Tf 72 120 Td (needle: a link to /land/from-pdf) Tj ET")
            link = add(b"<< /Type /Annot /Subtype /Link /Rect [72 110 400 140] /Border [0 0 0] "
                       b"/A << /S /URI /URI (http://127.0.0.1:8790/land/from-pdf) >> >>")
            annots = b" /Annots [%d 0 R]" % link
        stream = b"\n".join(lines)
        content = add(b"<< /Length %d >>\nstream\n%s\nendstream" % (len(stream), stream))
        kids.append(add(b"<< /Type /Page /Parent %d 0 R /MediaBox [0 0 612 792] "
                        b"/Resources << /Font << /F1 %d 0 R >> >> /Contents %d 0 R%s >>"
                        % (pages, font, content, annots)))
    objs[catalog - 1] = b"<< /Type /Catalog /Pages %d 0 R >>" % pages
    objs[pages - 1] = b"<< /Type /Pages /Kids [%s] /Count %d >>" % (
        b" ".join(b"%d 0 R" % k for k in kids), len(kids))
    out = bytearray(b"%PDF-1.4\n")
    offsets = []
    for i, body in enumerate(objs, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (i, body)
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1)
    for off in offsets:
        out += b"%010d 00000 n \n" % off
    out += b"trailer\n<< /Size %d /Root %d 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (
        len(objs) + 1, catalog, xref)
    with open(OUT, "wb") as f:
        f.write(out)
    print("wrote %s (%d bytes)" % (OUT, len(out)))


if __name__ == "__main__":
    main()
