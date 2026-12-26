"""Synthetic Kaji authority. One fixed builder, task and approved workflow."""
from dataclasses import dataclass, field


@dataclass
class Gateway:
    active: bool = True
    patch: str = "P1"
    receipts: dict = field(default_factory=dict)
    runs: dict = field(default_factory=dict)
    mail: list = field(default_factory=list)
    observations: set = field(default_factory=set)

    def check(self):
        if not self.active:
            raise PermissionError("binding revoked")

    def read_evidence(self, handle):
        self.check()
        if handle != "R9":
            raise PermissionError("evidence unavailable")
        return {"handle": handle, "summary": "Event 42 rendered twice. One receipt observed."}

    def submit(self, operation, key, target, patch):
        self.check()
        if not isinstance(key, str) or not key.isascii() or not key.isalnum() or len(key) > 32:
            raise ValueError("invalid request key")
        payload = (operation, target, patch)
        if key in self.receipts:
            original, receipt = self.receipts[key]
            if original != payload:
                raise ValueError("request conflict")
            return dict(receipt)
        if patch != self.patch:
            raise ValueError("stale patch")
        if (operation, target) == ("ask", "scout"):
            receipt = {"id": f"M{len(self.mail)+1}", "state": "stored"}
            self.mail.append((target, patch, "Check distinct write receipts for R9"))
        elif (operation, target) == ("start", "review"):
            if any(row["patch"] == patch for row in self.runs.values()):
                raise ValueError("review already requested")
            run = f"W{len(self.runs)+1}"
            self.runs[run] = {"id": run, "patch": patch, "state": "queued",
                              "requires": ["independent_review", "clean_tests"]}
            receipt = {"id": run, "state": "queued"}
        else:
            raise PermissionError("operation unavailable")
        self.receipts[key] = (payload, dict(receipt))
        return receipt

    def status(self, run):
        self.check()
        if run not in self.runs:
            raise PermissionError("run unavailable")
        row = self.runs[run]
        return {**row, "requires": list(row["requires"])}

    def observe(self, event_id, kind):
        # A worker has already filtered and mapped a vendor hook.
        self.check()
        if kind not in {"tool_finished", "turn_stopped"}:
            raise ValueError("unsupported hint")
        self.observations.add((event_id, kind))
