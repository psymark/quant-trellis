"""Private versioned JSONL worker, embedded in the Rust CLI."""

import sys

# PYTHONSAFEPATH is supported by the CPython versions accepted below.
sys.path[:] = [path for path in sys.path if path]

import hashlib
import json
import os
import threading
import types

PROTOCOL_VERSION = 1
MAX_MESSAGE_BYTES = 1_048_576


def read_request(stream):
    line = stream.readline(MAX_MESSAGE_BYTES)
    if not line.endswith(b"\n"):
        raise ValueError("missing or oversized Python worker request")
    envelope = json.loads(line)
    if envelope["protocol"] != PROTOCOL_VERSION:
        raise ValueError("unsupported Python worker protocol")
    return envelope["request"]


def reply(stream, kind, **fields):
    envelope = {"protocol": PROTOCOL_VERSION, "reply": {"kind": kind, **fields}}
    line = json.dumps(envelope, ensure_ascii=True, allow_nan=False).encode("ascii")
    if len(line) >= MAX_MESSAGE_BYTES:
        raise ValueError("Python worker reply exceeds the message limit")
    stream.write(line + b"\n")
    stream.flush()


def python_identity():
    if sys.implementation.name != "cpython" or sys.version_info < (3, 11):
        raise RuntimeError("Python strategies require CPython 3.11 or newer")
    # Linux exposes the actual executable even if its invocation path is a symlink.
    executable = "/proc/self/exe" if sys.platform == "linux" else sys.executable
    if sys.platform == "linux" and not os.path.exists(executable):
        executable = sys.executable
    with open(executable, "rb") as source:
        executable_sha256 = hashlib.file_digest(source, "sha256").hexdigest()
    return {
        "version": ".".join(str(part) for part in sys.version_info[:3]),
        "build": sys.version,
        "executable_sha256": executable_sha256,
    }


def load_strategy(source):
    name = "trellis_strategy"
    module = types.ModuleType(name)
    module.__file__ = "<trellis-strategy>"
    sys.modules[name] = module
    exec(compile(bytes(source), module.__file__, "exec", dont_inherit=True), vars(module))
    version = getattr(module, "TRELLIS_API_VERSION", None)
    if type(version) is not int or version != 1:
        raise ValueError("unsupported TRELLIS_API_VERSION, expected 1")
    strategy_id = getattr(module, "STRATEGY_ID", None)
    if not isinstance(strategy_id, str) or not strategy_id:
        raise ValueError("STRATEGY_ID must be a nonempty string")
    strategy_version = getattr(module, "STRATEGY_VERSION", None)
    if not isinstance(strategy_version, str):
        raise ValueError("STRATEGY_VERSION must be a semantic version string")
    callback = getattr(module, "on_close", None)
    if not callable(callback):
        raise ValueError("on_close must be callable")
    identity = {"id": strategy_id, "version": strategy_version, "api_version": version}
    return callback, identity


def run(requests, responses):
    request = read_request(requests)
    if request["kind"] != "load":
        raise ValueError("expected a Python worker load request")
    python = python_identity()
    on_close, strategy = load_strategy(request["source"])
    reply(responses, "ready", strategy=strategy, python=python)

    while True:
        request = read_request(requests)
        if request["kind"] == "stop":
            reply(responses, "stopped")
            return
        if request["kind"] != "on_close":
            raise ValueError("expected a Python worker on_close request")
        decision = on_close(request["context"])
        if not isinstance(decision, dict):
            raise TypeError("invalid Python strategy decision, expected a dictionary")
        try:
            reply(responses, "decision", decision=decision)
        except (TypeError, ValueError) as error:
            raise ValueError(f"invalid Python strategy decision: {error}") from error


def fatal_hook(report):
    # Capture both functions while the interpreter is fully initialized.
    exit_process = os._exit

    def abort(error):
        try:
            report(error)
        finally:
            exit_process(1)

    return abort


def main():
    # Preserve private protocol descriptors. Ordinary Python and native writes to
    # stdout become diagnostics, and strategy reads cannot consume protocol input.
    with os.fdopen(os.dup(0), "rb") as requests, os.fdopen(os.dup(1), "wb") as responses:
        os.dup2(2, 1)
        with open(os.devnull, "rb") as unused_input:
            os.dup2(unused_input.fileno(), 0)
        os.environ.pop("PATH", None)
        sys.unraisablehook = fatal_hook(sys.__unraisablehook__)
        # Thread.join() does not propagate exceptions back to the callback.
        threading.excepthook = fatal_hook(threading.__excepthook__)
        try:
            run(requests, responses)
        except BaseException as error:
            reply(responses, "error", message=f"{type(error).__name__}: {str(error)[:2048]}")
            return 1
    return 0


sys.exit(main())
