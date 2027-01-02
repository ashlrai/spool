#!/usr/bin/env python3
"""Pack the frozen anonymous Jan 1–2 local-only Spool receipt, not public merges."""
import base64
import hashlib
import json
from pathlib import Path

SOURCE = Path(__file__).with_name('observed-local-spool-work.json')
SHA = '2ee79a6c4c9577fc06a2eb6107a0d0b33cf0b160e37907de73dc70fa45b8086d'
FAMILIES = ['Antigravity', 'Codex', 'Devin', 'GLM', 'Unidentified']
OUTCOMES = ['replied', 'stopped', 'rejected']


def pack():
    data = SOURCE.read_bytes()
    assert hashlib.sha256(data).hexdigest() == SHA
    receipt = json.loads(data)
    out = bytearray()
    def var(n):
        assert isinstance(n, int) and n >= 0
        while n >= 128:
            out.append((n & 127) | 128)
            n >>= 7
        out.append(n)
    p = l = calls = 0
    for i, job in enumerate(receipt['jobs'], 1):
        assert job.keys() == {'seq', 'calls', 'local_passed_s', 'local_landed_s'}
        passed, landed = job['local_passed_s'], job['local_landed_s']
        assert job['seq'] == i and p <= passed <= landed and l <= landed
        assert 1 <= len(job['calls']) <= 2
        var((passed - p) * 2 + len(job['calls']) - 1)
        var(landed - l)
        p, l = passed, landed
        for call in job['calls']:
            assert call.keys() == {'start_s', 'end_s', 'family', 'outcome', 'role'}
            assert call['role'] == 'writer' and 0 <= call['start_s'] < call['end_s'] <= passed
            var(FAMILIES.index(call['family']) * 3 + OUTCOMES.index(call['outcome']))
            var(passed - call['end_s'])
            var(call['end_s'] - call['start_s'])
            calls += 1
    assert len(receipt['jobs']) == 362 and calls == 385 and l == 41577
    return base64.b64encode(out).decode()


if __name__ == '__main__':
    print(pack())
