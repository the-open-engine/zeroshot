import { Field } from './Field';
import type { MachineOption } from './machines';
import type { RunSizeCatalog } from './run-sizes';

function hardware({ vcpus, memoryMiB, diskGiB, gpu }: MachineOption) {
  const graphics = gpu ? ` · ${gpu.name} · ${gpu.memoryMiB / 1024} GiB VRAM` : '';
  return `${vcpus} vCPU · ${memoryMiB / 1024} GiB RAM · ${diskGiB} GiB disk${graphics}`;
}

function machineLabel(machine: MachineOption) {
  const lanes = machine.laneUnits === 1 ? '1 lane' : `${machine.laneUnits} lanes`;
  return `${machine.label} · ${lanes} · ${hardware(machine)}`;
}

export function RunSizePicker(p: {
  value?: string;
  runSizes?: RunSizeCatalog;
  machines?: readonly MachineOption[];
  invalid?: boolean;
  onChange: (value: string | undefined) => void;
}) {
  const offered = p.runSizes?.sizes.map(({ id }) => id) ?? p.machines?.map(({ size }) => size);
  const machines = p.machines?.filter((machine) => offered?.includes(machine.size));
  const choices = offered?.map((id) => {
    const machine = machines?.find(({ size }) => size === id);
    const description = p.runSizes?.sizes.find((size) => size.id === id)?.description;
    const fallback = description ? `${id} · ${description}` : id;
    return { value: id, label: machine ? machineLabel(machine) : fallback };
  });
  const missing = !!p.value && !choices?.some((option) => option.value === p.value);
  const unavailable = missing && offered !== undefined;
  const selected = machines?.find((machine) => machine.size === p.value);
  const defaultLabel = 'Use environment or target default';
  return (
    <Field label="Run size">
      {choices === undefined ? (
        <input
          value={p.value ?? ''}
          placeholder={defaultLabel}
          aria-invalid={p.invalid}
          onChange={(event) => p.onChange(event.target.value || undefined)}
        />
      ) : (
        <select
          className="run-size-select"
          value={p.value ?? ''}
          aria-invalid={p.invalid}
          onChange={(event) => p.onChange(event.target.value || undefined)}
        >
          <option value="" disabled={choices.length === 0}>
            {choices.length === 0 ? 'No sizes available' : defaultLabel}
          </option>
          {missing && (
            <option value={p.value} disabled={unavailable}>
              {p.value}
              {unavailable ? ' (unavailable)' : ''}
            </option>
          )}
          {choices.map(({ value, label }) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </select>
      )}
      {selected && (
        <small>
          <span className={selected.gpu ? 'gpu-specs' : 'cpu-specs'}>{hardware(selected)}</span>
          Starting this size with Boost uses {selected.laneUnits}{' '}
          {selected.laneUnits === 1 ? 'Boost' : 'Boosts'} for the run.
        </small>
      )}
    </Field>
  );
}
