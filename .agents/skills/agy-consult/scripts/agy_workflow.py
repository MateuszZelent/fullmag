"""Supervised task transitions. No CLI calls, shell execution or file changes."""
import hashlib


REMOTE = ("plan", "discuss", "execute")
LOCAL = ("propose", "approve", "verify", "stop")
PLANNING = (
    "Planning only. Critique the proposed plan using the current source and documentation. "
    "Identify risks, alternatives, missing tests and acceptance criteria. "
    "Do not implement, emit patches, assume approval or start another task.\n\n"
)
IMPLEMENT = (
    "Prepare only the assigned step as proposed code or a unified diff, including tests "
    "and documentation. Use paths relative to each workspace root. Explain the assumptions "
    "and what Codex should verify. Report blockers explicitly. No direct writes, commands, "
    "Git operations or claims of having run tests. Stop after your proposal.\n\n"
)


class PhaseError(ValueError):
    """The requested transition is unavailable in this topic."""


def arguments(command, parser):
    if command in ("execute", "verify"):
        parser.add_argument("--step", type=int, required=True, help="Current one-based checklist item")
    if command == "approve":
        parser.add_argument("--plan-id", required=True, help="ID of the plan the user accepted")
        parser.add_argument("--user-approved", action="store_true",
                            help="Attest to explicit user approval in this thread")
    if command == "verify":
        parser.add_argument("--turn", type=int, required=True, help="Proposal turn just reviewed")
        parser.add_argument("--outcome", choices=("accept", "revise", "blocked"), required=True)
        parser.add_argument("--tested", action="store_true")
        parser.add_argument("--docs-reviewed", action="store_true")


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()


def current(state):
    flow = state.get("workflow")
    if not flow or flow["phase"] in ("completed", "blocked"):
        raise PhaseError("An active agy-execute topic is required.")
    return flow


def summary(flow):
    return {k: v for k, v in flow.items() if k not in ("checklist", "evidence")}


def prepare(args, state, text):
    """Return one assignment and the transition to commit only on a successful reply."""
    if args.command == "plan":
        return PLANNING + text, {"phase": "planning", "rounds": 1}
    flow = current(state)
    if args.command == "discuss":
        if flow["phase"] != "planning" or flow["rounds"] >= 3:
            raise PhaseError("Discuss the plan only in rounds two and three before proposing it.")
        return PLANNING + text, {**flow, "rounds": flow["rounds"] + 1}
    if args.command != "execute" or flow["phase"] != "executing" or args.step != flow["step"]:
        raise PhaseError("Only the current approved step may run. Check the plan or pending review.")
    title, _, context = text.partition("\n")
    if digest(title.strip()) != flow["checklist"][args.step - 1]:
        raise PhaseError("The first line must match the current item of the approved checklist.")
    if flow.get("revision") and not context.strip():
        raise PhaseError("Include specific corrective feedback after the step title.")
    assignment = f"Step {args.step} of {flow['total']}.\n{text}"
    return IMPLEMENT + assignment, {**flow, "phase": "verifying"}


def decide(args, state, text):
    """Record a local human or Codex decision. Never forward evidence to the CLI."""
    flow = current(state)
    phase = flow["phase"]
    if args.command == "stop":
        return {**flow, "phase": "blocked", "evidence": digest(text)}
    if args.command == "propose":
        if phase not in ("planning", "awaiting_approval") or flow["rounds"] < 2:
            raise PhaseError("Finish two or three planning rounds before presenting a plan.")
        # Bind the ordered titles while the plan is still awaiting the user's decision.
        items = [line.removeprefix("- [ ]").strip() for line in text.splitlines()
                 if line == "- [ ]" or line.startswith("- [ ] ")]
        if not items or not all(items) or len(set(items)) != len(items):
            raise PhaseError("Include distinct nonempty steps in the plan as '- [ ] Title' lines.")
        binding = f"{state['conversation_id']}\0{state['turns']}\0{text}"
        return {**flow, "phase": "awaiting_approval", "plan_id": digest(binding),
                "checklist": [digest(item) for item in items]}
    if args.command == "approve":
        if phase != "awaiting_approval" or not args.user_approved or args.plan_id != flow["plan_id"]:
            raise PhaseError("Wait for explicit user approval of this exact plan.")
        items = [digest(line.strip()) for line in text.splitlines()]
        if not items or items != flow.get("checklist"):
            raise PhaseError("Use the exact step titles from the proposed plan in their original order.")
        return {**flow, "phase": "executing", "step": 1, "total": len(items)}
    if (args.command != "verify" or phase != "verifying" or args.step != flow["step"]
            or args.turn != state["turns"]):
        raise PhaseError("Review the current step and the exact proposal turn before proceeding.")
    updated = {**flow, "evidence": digest(text)}
    if args.outcome == "blocked":
        return {**updated, "phase": "blocked"}
    if args.outcome == "revise":
        return {**updated, "phase": "executing", "revision": True}
    if not (args.outcome == "accept" and args.tested and args.docs_reviewed):
        raise PhaseError("Acceptance requires local testing and documentation review.")
    updated.pop("revision", None)
    if args.step == flow["total"]:
        return {**updated, "phase": "completed"}
    return {**updated, "phase": "executing", "step": args.step + 1}
