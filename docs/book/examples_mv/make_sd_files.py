#!/usr/bin/env python3
# WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
# Licensed under CC BY-SA 4.0 (SPDX-License-Identifier: CC-BY-SA-4.0), like WebMV's documentation.
#
# Chapter 18: builds the small SD files of the old bicycle-shop application.
#
# An SD hashed file is a directory that holds two binary files, %0 and %1, so it cannot be shown
# as text. If you have an SD system you do not need this script: use your own files. For the
# book, this script writes four SD hashed files into the folder you name:
#
#     CUSTOMER  CUSTOMER.DIC  ORDERS  ORDERS.DIC
#
# The files are made with one group (modulus 1), so every record is in that group whatever its
# id; that is a valid SD file and wmv reads it as it reads any other. Usage:
#
#     python3 make_sd_files.py FOLDER

import datetime
import os
import struct
import sys

FM, VM, SM = b"\xfe", b"\xfd", b"\xfc"
G = 4096                      # group size
DAY0 = datetime.date(1967, 12, 31)


def day(iso):
    """The SD internal date: days since 31 December 1967."""
    y, m, d = (int(p) for p in iso.split("-"))
    return str((datetime.date(y, m, d) - DAY0).days)


def money(text):
    """The SD way to store 449.99 with MD2: the integer 44999."""
    whole, _, frac = text.partition(".")
    return str(int(whole + (frac + "00")[:2]))


def encode(fields):
    """Join fields with FM and the values of a list field with VM; text is UTF-8."""
    parts = []
    for f in fields:
        if isinstance(f, list):
            parts.append(VM.join(v.encode("utf-8") for v in f))
        else:
            parts.append(f.encode("utf-8"))
    return FM.join(parts)


def write_file(path, records):
    os.makedirs(path, exist_ok=True)
    entries = b""
    load = 0
    longest = 0
    for rid, fields in records:
        idb = rid.encode("utf-8")
        data = encode(fields)
        size = (8 + len(idb) + len(data) + 3) // 4 * 4
        entry = struct.pack("<hBBi", size, 0, len(idb), len(data)) + idb + data
        entry += b"\x00" * (size - len(entry))
        entries += entry
        load += size
        longest = max(longest, len(idb))
    used = 8 + len(entries)
    if used > G:
        raise SystemExit("too much data for one group: " + path)
    header = bytearray(G)
    struct.pack_into("<H", header, 0, 0x209A)        # magic
    struct.pack_into("<i", header, 2, G)             # group size
    struct.pack_into("<i", header, 6, 1)             # modulus
    struct.pack_into("<i", header, 10, 1)            # minimum modulus
    struct.pack_into("<i", header, 14, 3276)         # big-record size
    struct.pack_into("<h", header, 18, 80)           # split load
    struct.pack_into("<h", header, 20, 50)           # merge load
    struct.pack_into("<I", header, 22, load)         # load
    struct.pack_into("<i", header, 26, 1)            # mod value
    struct.pack_into("<h", header, 30, longest)      # longest id
    struct.pack_into("<H", header, 38, 0x0010)       # flags: case-insensitive ids
    header[44] = 2                                   # version
    struct.pack_into("<i", header, 436, 1858658292)  # creation time
    struct.pack_into("<q", header, 440, len(records) + 1)
    group = bytearray(G)
    struct.pack_into("<ihBB", group, 0, 0, used, 0, 0)
    group[8:8 + len(entries)] = entries
    with open(os.path.join(path, "%0"), "wb") as f:
        f.write(bytes(header) + bytes(group))
    overflow = bytearray(G)
    struct.pack_into("<H", overflow, 0, 0x209B)
    struct.pack_into("<i", overflow, 2, G)
    with open(os.path.join(path, "%1"), "wb") as f:
        f.write(bytes(overflow))


# ---- the data -------------------------------------------------------------------------------

customers = [
    # NAME, STATE, SINCE, PHONE (values), CREDIT.LIMIT, TAX.ID
    ("C1001", ["Zürich Bikes", "CA", day("2026-01-15"), ["555-0101", "555-0102"], money("5000.00"), "12-3456789"]),
    ("C1002", ["Acme Tools", "NY", day("2026-02-20"), ["555-0201"], money("1500.00"), "98-7654321"]),
    ("C1003", ["Blue Fox", "CA", day("2026-03-02"), ["555-0301", "555-0302", "555-0303"], money("2500.50"), "45-1234567"]),
    ("C1004", ["Rapid Wheels", "WA", day("2026-03-18"), [], money("0"), ""]),
]

orders = [
    # CUSTOMER, ORDER.DATE, STATUS, LINE.SKU, LINE.QTY, LINE.PRICE
    ("O1", ["C1001", day("2026-04-01"), "OPEN", ["BIKE-R56", "HELMET-L"], ["1", "2"], [money("449.99"), money("35.00")]]),
    ("O2", ["C1001", day("2026-04-09"), "PAID", ["LOCK-U"], ["3"], [money("19.95")]]),
    ("O3", ["C1003", day("2026-04-10"), "OPEN", ["TYRE-700", "TUBE-700"], ["2", "4"], [money("28.50"), money("6.25")]]),
    ("O4", ["C1002", day("2026-04-12"), "PAID", ["PUMP-F"], ["1"], [money("24.00")]]),
    # The mistakes an old file collects: a date that is text, a customer that does not exist.
    ("O5", ["C9999", "soon", "open", ["BELL-1"], ["12"], [money("4.50")]]),
]

customer_dic = [
    ("@ID", ["D", "0", "", "Cust#", "6L", "S", ""]),
    ("NAME", ["D", "1", "", "Name", "20L", "S", ""]),
    ("STATE", ["D", "2", "", "State", "5L", "S", ""]),
    ("SINCE", ["D", "3", "D4/", "Since", "10R", "S", ""]),
    ("PHONE", ["D", "4", "", "Phone", "14L", "M", ""]),
    ("CREDIT.LIMIT", ["D", "5", "MD2", "Credit limit", "10R", "S", ""]),
    ("TAX.ID", ["D", "6", "", "Tax id", "12L", "S", ""]),
    ("NAME.UP", ["I", "UPCASE(@RECORD<1>)", "", "Name in capitals", "20L", "S", ""]),
    ("SHORT.NAME", ["I", "@RECORD<1>[1,10]", "", "Short name", "10L", "S", ""]),
]

orders_dic = [
    ("@ID", ["D", "0", "", "Order#", "6L", "S", ""]),
    ("CUSTOMER", ["D", "1", "", "Cust#", "8L", "S", ""]),
    ("ORDER.DATE", ["D", "2", "D4/", "Date", "10R", "S", ""]),
    ("STATUS", ["D", "3", "", "Status", "8L", "S", ""]),
    ("LINE.SKU", ["D", "4", "", "Item", "12L", "M", "LINES"]),
    ("LINE.QTY", ["D", "5", "MD0", "Qty", "5R", "M", "LINES"]),
    ("LINE.PRICE", ["D", "6", "MD2", "Price", "10R", "M", "LINES"]),
]

if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: python3 make_sd_files.py FOLDER")
    out = sys.argv[1]
    write_file(os.path.join(out, "CUSTOMER"), customers)
    write_file(os.path.join(out, "CUSTOMER.DIC"), customer_dic)
    write_file(os.path.join(out, "ORDERS"), orders)
    write_file(os.path.join(out, "ORDERS.DIC"), orders_dic)
    # Copies of the two dictionaries with one item taken out, for the import. Chapter 18 describes
    # those two positions itself: CUSTOMER of ORDERS as a reference, TAX.ID of CUSTOMER as an
    # encrypted field. A dictionary import describes a position as a plain field, and the
    # command line cannot change that afterwards.
    write_file(os.path.join(out, "CUSTOMER.IMPORT.DIC"), [r for r in customer_dic if r[0] != "TAX.ID"])
    write_file(os.path.join(out, "ORDERS.IMPORT.DIC"), [r for r in orders_dic if r[0] != "CUSTOMER"])
    print("wrote CUSTOMER, ORDERS and their dictionaries (and the two .IMPORT.DIC copies) in", out)
