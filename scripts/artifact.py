#!/usr/bin/env python3
"""Copy private evidence to an unused path via the same bounded agent API."""
import argparse
import base64
import json
import subprocess
from pathlib import Path

def retrieve(engine,session,artifact):
    chunks = bytearray()
    offset = 0
    while offset is not None:
        row = json.loads(subprocess.check_output([engine,'--session',session,'artifact.read',
            '--id',artifact,'--offset',str(offset),'--bytes','262144']))
        if row['offset'] != len(chunks):
            raise ValueError("Unexpected slice offset")
        chunks.extend(base64.b64decode(row['data'],validate=True))
        offset = row['next']
    if len(chunks) != row['bytes']:
        raise ValueError("Incomplete artifact")
    return chunks

if __name__ == '__main__':
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument('session')
    cli.add_argument('artifact')
    cli.add_argument('file',type=Path)
    cli.add_argument('--engine',default='target/release/engine')
    args=cli.parse_args()
    raw=retrieve(args.engine,args.session,args.artifact)
    with args.file.open('xb') as f:
        f.write(raw)
    print(args.file)
