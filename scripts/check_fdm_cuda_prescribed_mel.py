"""Run and attest the prescribed-strain FDM CUDA field regression."""
import json
from pathlib import Path
import tempfile
from unittest.mock import patch

PREFIX = 'FDM_PRESCRIBED_MEL_REPORT '
SINGLE = 'cuda_fdm'
MULTILAYER = 'cuda_native_multilayer_convolution'


def runtime_case(provenance, fields):
    """Require actual strict CUDA execution and the available transfer evidence."""
    engine = provenance.get('execution_engine')
    precision = provenance.get('precision')
    if (engine not in (SINGLE, MULTILAYER) or precision not in ('single', 'double')
            or provenance.get('lossy_fallback_used') is not False):
        raise ValueError('Missing strict CUDA execution provenance')
    count = None
    if engine == SINGLE:
        receipt = provenance.get('fdm_gpu_execution_receipt') or {}
        if (receipt.get('validation_state') != 'validated' or receipt.get('executed') != SINGLE
                or receipt.get('fallback_count') != 0
                or type(receipt.get('executed_device_operator_mask')) is not int
                or receipt['executed_device_operator_mask'] <= 0
                or receipt.get('executed_host_operator_mask') != 0):
            raise ValueError('Invalid native CUDA execution receipt')
        count = (receipt.get('transfer_counts') or {}).get('observation_full_vector_d2h_bytes')
        if type(count) is not int or count < 0 or (fields and count == 0):
            raise ValueError('Missing full-field observation transfer accounting')
    else:
        telemetry = provenance.get('fdm_multilayer_transfer_telemetry') or {}
        if telemetry.get('execution_shape') != MULTILAYER:
            raise ValueError('Missing native multilayer CUDA telemetry')
    return dict(engine=engine, precision=precision, fields=fields, observation_d2h_bytes=count)


def validate_report(stdout):
    lines = stdout.decode('utf-8', 'strict').splitlines()
    reports = [line[len(PREFIX):] for line in lines if line.startswith(PREFIX)]
    if len(reports) != 1:
        raise ValueError('Missing or duplicate prescribed MEL report')
    cases = json.loads(reports[0])
    expected = {(engine, precision, fields) for precision in ('single', 'double')
                for engine, fields in ((SINGLE, True), (MULTILAYER, True), (MULTILAYER, False))}
    if not isinstance(cases, list) or len(cases) != len(expected):
        raise ValueError('Incomplete prescribed MEL report')
    seen = set()
    for case in cases:
        if (not isinstance(case, dict) or type(case.get('engine')) is not str
                or type(case.get('precision')) is not str or type(case.get('fields')) is not bool):
            raise ValueError('Malformed CUDA case')
        key = (case['engine'], case['precision'], case['fields'])
        if key not in expected or key in seen or type(key[2]) is not bool:
            raise ValueError('Unexpected or duplicate CUDA case')
        count = case.get('observation_d2h_bytes')
        if key[0] == SINGLE and (type(count) is not int or count <= 0):
            raise ValueError('Missing observation transfer bytes')
        if key[0] == MULTILAYER and count is not None:
            raise ValueError('Unexpected multilayer transfer counter')
        seen.add(key)
    return {'verified_runs': len(seen)}


def main():
    # Reuse the numerical assertions from the existing GPU regression.
    import sys
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'examples/validation'))
    import test_task07_fdm_cpu_reference as cpu
    import test_task08_fdm_gpu_cuda as gpu

    cases = []
    original = cpu.run_problem_direct
    with tempfile.TemporaryDirectory(prefix='fdm_prescribed_mel_') as directory:
        def checked_run(ir, *, until=1.0e-12, keep_dir=None):
            output = Path(directory) / str(len(cases))
            result = original(ir, until=until, keep_dir=output)
            rc, parsed, out_dir, combined = result
            if rc != 0 or parsed is None:
                raise RuntimeError(f'CUDA run failed ({rc}): {combined}')
            metadata = json.loads((out_dir / 'metadata.json').read_text(encoding='utf-8'))
            outputs = ir['study']['sampling']['outputs']
            fields = any(item.get('kind') == 'field' and item.get('name') in ('H_mel', 'eden_mel')
                         for item in outputs)
            cases.append(runtime_case(metadata['execution_provenance'], fields))
            return result

        with patch.object(cpu, 'run_problem_direct', checked_run):
            gpu.test_v2_prescribed_field_and_energy_gpu()
    report = PREFIX + json.dumps(cases, sort_keys=True, allow_nan=False)
    validate_report(report.encode())
    print(report, flush=True)


if __name__ == '__main__':
    main()
