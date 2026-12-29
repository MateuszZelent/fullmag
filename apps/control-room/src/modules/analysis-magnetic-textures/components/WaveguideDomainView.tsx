"use client";

import { useCallback, type JSX } from "react";
import type { EChartsOption } from "echarts";
import { useAnalysisContextStore } from "@/kernel/analysis";
import { nearestTextureTimeIndex } from "../textureTimeCursor";

import {
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";

import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import { WaveguideMapView } from "./WaveguideMapView";

export function WaveguideDomainView(): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const waveguide = useMagneticTexturesSelector((s) => s.waveguide);
  const cursorIdx = useMagneticTexturesSelector((s) => s.waveguideCursorIndex);
  const mapOnlyTime = useMagneticTexturesSelector(s => s.waveguideMapTimeS);
  const showingMeasurement = waveguide.resultId !== null && waveguide.activeProtocol === waveguide.measuredProtocol;
  const mapResultId = showingMeasurement ? waveguide.resultId : null;
  const shortTrack = waveguide.fieldFrameCount !== null && waveguide.timeS.length > 0 &&
    waveguide.timeS.length < waveguide.fieldFrameCount;
  const clampedIdx = Math.max(0, Math.min(waveguide.timeS.length - 1, cursorIdx));
  const activeTimeNs = (waveguide.timeS[clampedIdx] ?? 0) * 1e9;
  const activeS_Nm = (waveguide.sCurvilinearM[clampedIdx] ?? 0) * 1e9;
  const activeU_Nm = (waveguide.uTransverseM[clampedIdx] ?? 0) * 1e9;
  const activeClearanceNm = (waveguide.edgeClearanceM[clampedIdx] ?? 0) * 1e9;

  const trajectoryOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => ({
      animation: false,
      backgroundColor: "transparent",
      legend: { top: 0, textStyle: { color: palette.textSecondary, fontSize: 10 } },
      tooltip: {
        trigger: "axis",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderControl,
        textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      grid: { left: 56, right: 16, top: 34, bottom: 38 },
      xAxis: {
        type: "value",
        name: "Time t (ns)",
        nameLocation: "middle",
        nameGap: 24,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      yAxis: {
        type: "value",
        name: "Waveguide coordinate / clearance (nm)",
        nameLocation: "middle",
        nameGap: 42,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      series: [
        {
          name: "Longitudinal s(t)",
          type: "line",
          showSymbol: false,
          lineStyle: { color: palette.accent, width: 2.2 },
          data: waveguide.timeS.map((t, i) => [t * 1e9, Number.isFinite(waveguide.sCurvilinearM[i]) ? waveguide.sCurvilinearM[i]! * 1e9 : "-"]),
        },
        {
          name: "Transverse u(t)",
          type: "line",
          showSymbol: false,
          lineStyle: { color: palette.series[4] ?? palette.live, width: 1.8 },
          data: waveguide.timeS.map((t, i) => [t * 1e9, Number.isFinite(waveguide.uTransverseM[i]) ? waveguide.uTransverseM[i]! * 1e9 : "-"]),
        },
        {
          name: "Edge clearance d_edge(t)",
          type: "line",
          showSymbol: false,
          lineStyle: { color: palette.warning, width: 1.5, type: "dashed" },
          data: waveguide.timeS.map((t, i) => [t * 1e9, Number.isFinite(waveguide.edgeClearanceM[i]) ? waveguide.edgeClearanceM[i]! * 1e9 : "-"]),
        },
      ],
    }),
    [waveguide],
  );

  const probeTimeOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => ({
      animation: false,
      backgroundColor: "transparent",
      legend: { top: 0, textStyle: { color: palette.textSecondary, fontSize: 10 } },
      tooltip: {
        trigger: "axis",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderControl,
        textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      grid: { left: 56, right: 16, top: 34, bottom: 38 },
      xAxis: {
        type: "value",
        name: "Time t (ns)",
        nameLocation: "middle",
        nameGap: 24,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      yAxis: {
        type: "value",
        name: "Probe wave amplitude (1)",
        nameLocation: "middle",
        nameGap: 42,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      series: [
        {
          name: "Background-subtracted incident signal",
          type: "line",
          showSymbol: false,
          lineStyle: { color: palette.info, width: 1.8 },
          data: waveguide.probeTimeS.map((t, i) => [t * 1e9, waveguide.probeUpstreamSignal[i] ?? "-"]),
        },
        {
          name: "Downstream probe",
          type: "line",
          showSymbol: false,
          lineStyle: { color: palette.success, width: 2 },
          data: waveguide.probeDownstreamSignal.length ? waveguide.probeTimeS.map((t, i) => [t * 1e9, waveguide.probeDownstreamSignal[i] ?? "-"]) : [],
        },
      ],
    }),
    [waveguide],
  );

  const scatteringOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => ({
      animation: false,
      backgroundColor: "transparent",
      legend: { top: 0, textStyle: { color: palette.textSecondary, fontSize: 10 } },
      tooltip: {
        trigger: "axis",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderControl,
        textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      grid: { left: 56, right: 16, top: 34, bottom: 38 },
      xAxis: {
        type: "value",
        name: "Spin-wave frequency f (GHz)",
        nameLocation: "middle",
        nameGap: 24,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      yAxis: {
        type: "value",
        min: 0,
        max: 1.05,
        name: waveguide.fluxNormalized ? "Flux ratio T, R, 1−T−R" : "Amplitude ratio |t(f)|",
        nameLocation: "middle",
        nameGap: 42,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      series:
        waveguide.fluxNormalized &&
        waveguide.transmissionPowerT &&
        waveguide.reflectionPowerR &&
        waveguide.balanceResidual
          ? [
              {
                name: "Transmission T(f)",
                type: "line",
                showSymbol: false,
                lineStyle: { color: palette.success, width: 2.2 },
                data: waveguide.frequenciesHz.map((f, i) => [
                  f * 1e-9,
                  waveguide.transmissionPowerT?.[i] ?? "-",
                ]),
              },
              {
                name: "Reflection R(f)",
                type: "line",
                showSymbol: false,
                lineStyle: { color: palette.danger, width: 2 },
                data: waveguide.frequenciesHz.map((f, i) => [
                  f * 1e-9,
                  waveguide.reflectionPowerR?.[i] ?? "-",
                ]),
              },
              {
                name: "Loss / internal 1−T−R",
                type: "line",
                showSymbol: false,
                lineStyle: { color: palette.warning, width: 1.5, type: "dashed" },
                data: waveguide.frequenciesHz.map((f, i) => [
                  f * 1e-9,
                  waveguide.balanceResidual?.[i] ?? "-",
                ]),
              },
            ]
          : [
              {
                name: "Amplitude ratio |t(f)|",
                type: "line",
                showSymbol: false,
                lineStyle: { color: palette.accent, width: 2.2 },
                data: waveguide.frequenciesHz.map((f, i) => [
                  f * 1e-9,
                  waveguide.amplitudeRatioTransmitted[i] ?? "-",
                ]),
              },
            ],
    }),
    [waveguide],
  );

  const handleTimeCursorSelect = useCallback((params: ScientificEChartPointSelectParams) => {
    magneticTexturesStore.setWaveguideCursorIndex(params.dataIndex, analysisContext);
  }, [analysisContext]);
  const handleProbeCursorSelect = useCallback((params: ScientificEChartPointSelectParams) => {
    const time = waveguide.probeTimeS[params.dataIndex];
    const index = time == null ? null : nearestTextureTimeIndex(waveguide.timeS, time);
    if (index !== null) magneticTexturesStore.setWaveguideCursorIndex(index, analysisContext);
  }, [analysisContext, waveguide.probeTimeS, waveguide.timeS]);

  const handleMapTimeSelect = useCallback((timeS: number) => {
    magneticTexturesStore.setWaveguideMapTime(timeS, analysisContext);
  }, [analysisContext]);

  const activeProtocolMeta =
    waveguide.protocols.find((p) => p.id === waveguide.activeProtocol) ?? waveguide.protocols[0];

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}>
      <section className="fm-magtex-card" aria-label="Waveguide Hall angle and W0-W5 protocol">
        <div className="fm-magtex-card__header">
          <div>
            <h3 className="fm-magtex-card__title">
              Waveguide Curvilinear Transport, Spin-Wave Scattering &amp; W0–W5 Backaction
            </h3>
            <p className="fm-magtex-card__subtitle">{showingMeasurement ? waveguide.glsGateSummary : "Protocol not loaded."}</p>
          </div>
          {showingMeasurement && <span
            className={
              waveguide.glsQualified
                ? "fm-magtex-pill fm-magtex-pill--qualified"
                : "fm-magtex-pill fm-magtex-pill--diagnostic"
            }
            data-testid="magtex-waveguide-gls-pill"
          >
            {waveguide.glsQualified && waveguide.glsHallAngleDeg !== null
              ? "Qualified θ_SkH = " + waveguide.glsHallAngleDeg.toFixed(1) + "°"
                + (waveguide.glsHallAngleStdDeg == null ? "" : " ± " + waveguide.glsHallAngleStdDeg.toFixed(1) + "°")
              : waveguide.kinematicAngleDeg == null ? "Hall angle unavailable" : "Diagnostic θ_kin = " + waveguide.kinematicAngleDeg.toFixed(1) + "°"}
          </span>}
        </div>

        <div className="fm-magtex-choice-grid" role="radiogroup" aria-label="W0 to W5 control protocols">
          {waveguide.protocols.map((prot) => (
            <label key={prot.id} className="fm-magtex-choice-card">
              <input
                type="radio"
                name="magtex-waveguide-protocol"
                checked={waveguide.activeProtocol === prot.id}
                onChange={() => magneticTexturesStore.setWaveguideProtocol(prot.id)}
              />
              <span style={{ fontWeight: "var(--fm-font-weight-semibold)" }}>{prot.title}</span>
              <span className="fm-magtex-card__subtitle">{prot.summary}</span>
            </label>
          ))}
        </div>

        {!showingMeasurement && <p>No measurement is loaded for this protocol. Run the corresponding analysis to view it.
          {waveguide.resultId && <button className="fm-magtex-btn" type="button"
            onClick={()=>magneticTexturesStore.setWaveguideProtocol(waveguide.measuredProtocol)}>Return to measured result</button>}
        </p>}
        {showingMeasurement && shortTrack && <p role="status">The selected track covers {waveguide.timeS.length} of {waveguide.fieldFrameCount} field frames.
          Motion is available only at the observed times.</p>}
        {showingMeasurement && mapOnlyTime !== null && <p role="status">No track sample at this map time.
          The trajectory cursor stays at its last measured position.</p>}
        {showingMeasurement && waveguide.timeS.length > 0 && <div className="fm-magtex-field-row">
          <label htmlFor="magtex-waveguide-cursor">
            Synchronized Cursor:{" "}
            <span className="fm-magtex-mono">
              t = {activeTimeNs.toFixed(2)} ns · s = {activeS_Nm.toFixed(1)} nm · u ={" "}
              {activeU_Nm.toFixed(1)} nm · d_edge = {activeClearanceNm.toFixed(1)} nm
            </span>
          </label>
          <input
            id="magtex-waveguide-cursor"
            type="range"
            min={0}
            max={Math.max(0, waveguide.timeS.length - 1)}
            value={clampedIdx}
            aria-label="Synchronized waveguide time cursor"
            onChange={(e) => magneticTexturesStore.setWaveguideCursorIndex(Number(e.target.value), analysisContext)}
          />
        </div>}
      </section>

      {mapResultId && <WaveguideMapView key={mapResultId} resultId={mapResultId}
        cursorTimeS={mapOnlyTime ?? waveguide.timeS[clampedIdx] ?? null}
        corePositionM={mapOnlyTime === null && Number.isFinite(waveguide.sCurvilinearM[clampedIdx]) ? waveguide.sCurvilinearM[clampedIdx]! : null}
        onTimeSelect={handleMapTimeSelect} />}
      {showingMeasurement && <>
      {waveguide.netWaveDisplacementSM.length > 0 && <section className="fm-magtex-card">
        <h3 className="fm-magtex-card__title">Displacement relative to the control</h3>
        <p>Last measured difference along the guide {(waveguide.netWaveDisplacementSM.at(-1)! * 1e9).toPrecision(4)} nm
          {waveguide.netWaveDisplacementUM.length ? " · transverse " + (waveguide.netWaveDisplacementUM.at(-1)! * 1e9).toPrecision(4) + " nm" : ""}
        </p>
        <p>{waveguide.controlWarnings.join(" · ") || "No control warnings reported."}</p>
      </section>}
      <div className="fm-magtex-grid-2">
        <section
          className="fm-magtex-card fm-magtex-region"
          aria-label="Curvilinear s and u trajectory and edge clearance"
        >
          <h3 className="fm-magtex-card__title">Curvilinear (s, u) Trajectory &amp; Clearance</h3>
          <ScientificEChart
            ariaLabel="Waveguide curvilinear s and u trajectory"
            height={240}
            optionBuilder={trajectoryOptionBuilder}
            onPointSelect={handleTimeCursorSelect}
          />
        </section>

        <section
          className="fm-magtex-card fm-magtex-region"
          aria-label="Upstream and downstream probe packets"
        >
          <h3 className="fm-magtex-card__title">Directional Probe Wavepackets</h3>
          <ScientificEChart
            ariaLabel="Waveguide upstream and downstream probe wavepackets"
            height={240}
            optionBuilder={probeTimeOptionBuilder}
            onPointSelect={handleProbeCursorSelect}
          />
        </section>
      </div>

      <section
        className="fm-magtex-card fm-magtex-region"
        aria-label="Directional spin-wave transmission and reflection"
      >
        <div className="fm-magtex-card__header">
          <h3 className="fm-magtex-card__title">
            Directional Scattering T(f), R(f) &amp; Conservation Residual
          </h3>
          <span
            className={
              activeProtocolMeta?.stationaryValid
                ? "fm-magtex-pill fm-magtex-pill--qualified"
                : "fm-magtex-pill fm-magtex-pill--diagnostic"
            }
          >
            {activeProtocolMeta?.stationaryValid
              ? "Stationary target (T + R ≤ 1 valid)"
              : "Power balance requires qualified flux normalization"}
          </span>
        </div>
        {waveguide.movingScattering && <p>
          {waveguide.movingScattering.stationary ? "Stationary window" : "Nonstationary scattering"} ·
          {" " }{waveguide.movingScattering.reason ?? "No reason code"} · sideband ratio {waveguide.movingScattering.sidebandRatio ?? "unavailable"}
        </p>}
        <ScientificEChart
          ariaLabel="Waveguide spin-wave transmission and reflection spectrum"
          height={250}
          optionBuilder={scatteringOptionBuilder}
        />
      </section>
      </>}
    </div>
  );
}
