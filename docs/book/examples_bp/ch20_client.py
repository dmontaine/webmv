# WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
# Licensed under CC BY-SA 4.0 (SPDX-License-Identifier: CC-BY-SA-4.0), like WebMV's documentation.
# Chapter 20, section 20.10: the Python client reads, changes and queries a record
# Run:  WMV_SOCKET=./wmv.sock WMV_TOKEN=wmv_... PYTHONPATH=/path/to/webmv/clients/python python3 ch20_client.py
import os

from webmv import Client, Conflict

db = Client(os.environ["WMV_SOCKET"], token=os.environ["WMV_TOKEN"])

rec = db.get_record("shop", "CUSTOMERS", "C1002")
print("read:", rec.id, rec.get("NAME"), rec.get("STATE"))

rec.set("STATE", "CA")
db.save_record("shop", "CUSTOMERS", rec)
print("saved: the state is now", rec.get("STATE"))

# a second program still holds the record as it was read first
old = db.get_record("shop", "CUSTOMERS", "C1003")
rec3 = db.get_record("shop", "CUSTOMERS", "C1003")
rec3.set("STATE", "WA")
db.save_record("shop", "CUSTOMERS", rec3)
old.set("STATE", "OR")
try:
    db.save_record("shop", "CUSTOMERS", old)
except Conflict as e:
    print("refused:", e.code, "- the state in the database is", e.current.get("STATE"))

result = db.query("shop", "LIST CUSTOMERS NAME WHERE STATE = :s", params={"s": "CA"})
for row in result.dicts():
    print(row["ID"], row["NAME"])
