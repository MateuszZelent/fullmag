import { runnerDeviceCapabilities } from "@/kernel/api/microLabRunners";

export function RunnerCapabilityGroups({
  lanes,
  partition,
}: {
  readonly lanes: readonly string[];
  readonly partition: string;
}) {
  const groups = runnerDeviceCapabilities(lanes, partition);
  return (
    <div aria-label="Solver capabilities" className="fm-runner-capabilities" role="group">
      {groups.length ? groups.map((group) => (
        <p className="fm-runner-capabilities__group" key={group.device}>
          <strong>{group.label}</strong>
          <span className="fm-runner-capabilities__items">
            {group.capabilities.map((capability) => (
              <span key={capability.label}>{capability.label}</span>
            ))}
          </span>
        </p>
      )) : (
        <p className="fm-runner-capabilities__empty">No recognized solver capabilities were reported.</p>
      )}
    </div>
  );
}
