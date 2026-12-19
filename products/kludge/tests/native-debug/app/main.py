"""The Python half of the mixed debug proof.

Calls nativedemo.add_scaled([1, 2, 3], 5) once a second and prints the
result, forever, so a debugger can attach to it and detach again.
dap_proof.py breaks on the line marked BREAK-PY in step().

NATIVEDEMO_IMPORT_AFTER=<seconds> delays `import nativedemo` until that
long after start, so a native debugger attached earlier sees its source
breakpoint pending until the extension's .so is loaded.
"""

import importlib
import os
import sys
import time

_native = None


def native():
    global _native
    if _native is None:
        _native = importlib.import_module("nativedemo")
        print(f"imported nativedemo from {_native.__file__}", flush=True)
    return _native


def step(n):
    xs = [1, 2, 3]
    k = 5
    total = native().add_scaled(xs, k)
    print(f"tick {n}: add_scaled({xs}, {k}) = {total}", flush=True)  # BREAK-PY
    return total


def main():
    delay = float(os.environ.get("NATIVEDEMO_IMPORT_AFTER", "0"))
    start = time.monotonic()
    print(f"app pid {os.getpid()} python {sys.version.split()[0]}", flush=True)
    n = 0
    while True:
        if _native is None and time.monotonic() - start < delay:
            print("waiting to import nativedemo", flush=True)
        else:
            n += 1
            step(n)
        time.sleep(1)


if __name__ == "__main__":
    main()
