"use client";

import { SlidersHorizontal } from "lucide-react";
import { useState, type ReactNode } from "react";

import {
  Accordion,
  AccordionContent,
  AccordionItem,
  AccordionTrigger,
} from "@/shared/ui/Accordion";
import { Input } from "@/shared/ui/Input";
import { Slider } from "@/shared/ui/Slider";
import { TabsContent } from "@/shared/ui/Tabs";
import {
  VIEWPORT_3D_QUALITY_PROFILE_LABELS,
} from "@/shared/viewport3dQualityLabels";
import { normalizeViewport3DFdmCellBudget } from "../viewport3dAppearancePreferences";

import { Viewport3DInspectorTemplateShell } from "./Viewport3DSettingsAndExportSpecs";
import { Viewport3DQualityControl } from "./Viewport3DQualityControl";
import {
  Choice,
  SettingsGroup,
  TogglePreference,
} from "./Viewport3DSettingsPrimitives";
import { Viewport3DVisualizationModeControl } from "./Viewport3DVisualizationModeControl";
import { viewport3dStore, useViewport3DCommandState } from "../viewport3dStore";
import type {
  Viewport3DDynamicPeelMode,
  Viewport3DDynamicPeelStyle,
  Viewport3DTrimAxis,
  Viewport3DTrimMode,
  Viewport3DTrimScope,
} from "../viewport3dTrimModel";

export type Viewport3DSettingsSection = "view" | "appearance" | "quality";

type Viewport3DSettingsContentProps = {
  activeSection: Viewport3DSettingsSection;
  onSectionChange: (section: Viewport3DSettingsSection) => void;
  onCommand: (id: string) => void;
  cameraContent: ReactNode;
};

const SETTINGS_SECTIONS: readonly {
  id: Viewport3DSettingsSection;
  label: string;
}[] = [
  { id: "view", label: "View" },
  { id: "appearance", label: "Appearance" },
  { id: "quality", label: "Quality" },
];

export function Viewport3DSettingsContent({
  activeSection,
  onCommand,
  onSectionChange,
  cameraContent,
}: Viewport3DSettingsContentProps) {
  const state = useViewport3DCommandState();
  const appearance = state.appearance;
  const isTemporaryCapture = state.visualProfileId === "capture" &&
    state.captureReturnProfileId !== null;
  const selectedQuality = state.visualProfileId === "capture" &&
    state.captureReturnProfileId !== null
    ? state.captureReturnProfileId
    : state.visualProfileId;
  const currentQualityLabel = selectedQuality === "capture"
    ? "Capture"
    : VIEWPORT_3D_QUALITY_PROFILE_LABELS[selectedQuality];
  const renderModeLabel = appearance.renderMode === "presentation"
    ? "Presentation"
    : "Scientific";

  return (
    <Viewport3DInspectorTemplateShell
      aboveTabs={<Viewport3DVisualizationModeControl />}
      activeTab={activeSection}
      ariaLabel="3D View Settings"
      breadcrumbAriaLabel="3D view breadcrumb"
      breadcrumbCurrent="3D View"
      facts={[
        { id: "mode", label: "Mode", value: renderModeLabel },
        { id: "frame", label: "Frame", value: state.widgets.dimensionFrameMode },
        { id: "quality", label: "Quality", value: currentQualityLabel },
      ]}
      footerStatusText="Live · 3D viewport settings apply immediately"
      icon={SlidersHorizontal}
      onTabChange={(value) => {
        if (isViewport3DSettingsSection(value)) onSectionChange(value);
      }}
      ownerId="viewport-3d.settings"
      stateLabel="Live"
      stateTone="live"
      subtitle="Camera, appearance and render quality"
      tabs={SETTINGS_SECTIONS}
      tabsAriaLabel="3D view settings sections"
      title="3D View"
    >
      <TabsContent forceMount hidden={activeSection !== "view"} className="fm-viewport-3d-settings__panel pb-16" value="view">
            <div className="fm-viewport-3d-settings__camera-content">
              {cameraContent}
            </div>

            <SettingsGroup
              onReset={() => onCommand("viewport-3d.reset-appearance-frame")}
              resetLabel="Reset reference frame"
              title="Reference frame"
            >
              <Choice
                id="fm-view-frame"
                label="Grid and axes"
                onChange={(value) => viewport3dStore.setDimensionFrameMode(value as "floor" | "cage" | "off")}
                options={[["floor", "Floor"], ["cage", "Floor and vertical planes"], ["off", "Off"]]}
                value={state.widgets.dimensionFrameMode}
              />
              <Choice
                id="fm-view-origin"
                label="Scale coordinates"
                onChange={(value) => viewport3dStore.setAppearance({ dimensionOrigin: value as typeof appearance.dimensionOrigin })}
                options={[["frame-center", "Relative to frame center"], ["world", "World coordinates"]]}
                value={appearance.dimensionOrigin}
              />
              <Choice
                id="fm-view-density"
                label="Grid density"
                onChange={(value) => viewport3dStore.setDimensionFrameDensity(value as typeof state.widgets.dimensionFrameDensity)}
                options={[["auto", "Auto"], ["coarse", "Coarse"], ["fine", "Fine"]]}
                value={state.widgets.dimensionFrameDensity}
              />
              <Choice
                id="fm-view-annotations"
                label="Scale annotations"
                onChange={(value) => viewport3dStore.setDimensionFrameAnnotation(value as typeof state.widgets.dimensionFrameAnnotation)}
                options={[["ticks", "Tick scales"], ["extents", "Overall dimensions"], ["both", "Ticks and dimensions"]]}
                value={state.widgets.dimensionFrameAnnotation}
              />
              <Choice
                id="fm-view-scale-unit"
                label="Scale unit"
                onChange={(value) => viewport3dStore.setScaleUnitMode(value as typeof state.widgets.scaleUnitMode)}
                options={[["auto", "Auto (SI)"], ["nm", "nm"], ["um", "µm"], ["mm", "mm"], ["m", "m"]]}
                value={state.widgets.scaleUnitMode}
              />
              <TogglePreference
                description="Reference lines remain visible when labels are hidden."
                id="fm-view-scale-labels"
                label="Scale labels"
                onCheckedChange={(visible) => viewport3dStore.setScaleLabelsVisible(visible)}
                checked={state.widgets.scaleLabelsVisible}
              />
              <RangePreference
                id="fm-view-grid-contrast"
                label="Grid contrast"
                max={2}
                min={0.25}
                onChange={(gridOpacity) => viewport3dStore.setAppearance({ gridOpacity })}
                step={0.05}
                value={appearance.gridOpacity}
              />
            </SettingsGroup>

            <SettingsGroup
              onReset={() => viewport3dStore.setMechanicalWarpScale(0)}
              resetLabel="Reset displacement warp"
              title="Mechanical deformation warp"
            >
              <RangePreference
                id="fm-view-mechanical-warp-scale"
                label="Warp scale s_warp (x + s·u)"
                max={1000}
                min={0}
                onChange={(scale) => viewport3dStore.setMechanicalWarpScale(scale)}
                step={1}
                value={state.widgets.mechanicalWarpScale}
              />
              <p className="fm-viewport-3d-settings__help">
                Deforms mechanical solid vertices (Ω_mech) by x + s_warp·u without distorting airbox vertices.
              </p>
            </SettingsGroup>

            <SettingsGroup
              onReset={() => viewport3dStore.resetTrim()}
              resetLabel="Reset 3D trim"
              title="3D Trim & Cutaway"
            >
              <Choice
                id="fm-view-trim-mode"
                label="Cutaway mode"
                onChange={(value) => viewport3dStore.setTrim({ mode: value as Viewport3DTrimMode })}
                options={[
                  ["off", "Off"],
                  ["plane", "Plane"],
                  ["box", "Box"],
                  ["corner", "Octant"],
                ]}
                value={state.widgets.trim.mode}
              />
              <Choice
                id="fm-view-trim-scope"
                label="Trim scope"
                onChange={(value) => viewport3dStore.setTrim({ scope: value as Viewport3DTrimScope })}
                options={[
                  ["scene", "Whole scene"],
                  ["selected", "Selected object"],
                ]}
                value={state.widgets.trim.scope}
              />
              {state.widgets.trim.mode === "plane" ? (
                <>
                  <Choice
                    id="fm-view-trim-axis"
                    label="Cut plane axis"
                    onChange={(value) => viewport3dStore.setTrim({ axis: value as Viewport3DTrimAxis })}
                    options={[
                      ["x", "X axis"],
                      ["y", "Y axis"],
                      ["z", "Z axis"],
                    ]}
                    value={state.widgets.trim.axis}
                  />
                  <RangePreference
                    id="fm-view-trim-position"
                    label="Cut position"
                    max={1}
                    min={0}
                    onChange={(position) => viewport3dStore.setTrim({ position })}
                    step={0.01}
                    value={state.widgets.trim.position}
                  />
                  <RangePreference
                    id="fm-view-trim-azimuth"
                    label="Tilt azimuth (deg)"
                    max={180}
                    min={-180}
                    onChange={(azimuthDeg) => viewport3dStore.setTrim({ azimuthDeg })}
                    step={1}
                    value={state.widgets.trim.azimuthDeg}
                  />
                  <RangePreference
                    id="fm-view-trim-elevation"
                    label="Tilt elevation (deg)"
                    max={90}
                    min={-90}
                    onChange={(elevationDeg) => viewport3dStore.setTrim({ elevationDeg })}
                    step={1}
                    value={state.widgets.trim.elevationDeg}
                  />
                </>
              ) : null}
              {state.widgets.trim.mode === "box" ? (
                <>
                  {(
                    [
                      ["x", 0, "X"],
                      ["y", 1, "Y"],
                      ["z", 2, "Z"],
                    ] as const
                  ).map(([axis, idx, label]) => (
                    <div key={axis} className="fm-viewport-3d-settings__field-list">
                      <RangePreference
                        id={`fm-view-trim-box-${axis}-min`}
                        label={`${label} min`}
                        max={0.98}
                        min={0}
                        onChange={(next) => {
                          const nextMin: [number, number, number] = [
                            state.widgets.trim.boxMin[0],
                            state.widgets.trim.boxMin[1],
                            state.widgets.trim.boxMin[2],
                          ];
                          nextMin[idx] = next;
                          viewport3dStore.setTrim({ boxMin: nextMin });
                        }}
                        step={0.01}
                        value={state.widgets.trim.boxMin[idx]}
                      />
                      <RangePreference
                        id={`fm-view-trim-box-${axis}-max`}
                        label={`${label} max`}
                        max={1}
                        min={0.02}
                        onChange={(next) => {
                          const nextMax: [number, number, number] = [
                            state.widgets.trim.boxMax[0],
                            state.widgets.trim.boxMax[1],
                            state.widgets.trim.boxMax[2],
                          ];
                          nextMax[idx] = next;
                          viewport3dStore.setTrim({ boxMax: nextMax });
                        }}
                        step={0.01}
                        value={state.widgets.trim.boxMax[idx]}
                      />
                    </div>
                  ))}
                </>
              ) : null}
              {state.widgets.trim.mode === "corner" ? (
                <>
                  {(
                    [
                      ["x", 0, "X"],
                      ["y", 1, "Y"],
                      ["z", 2, "Z"],
                    ] as const
                  ).map(([axis, idx, label]) => (
                    <RangePreference
                      key={axis}
                      id={`fm-view-trim-corner-${axis}`}
                      label={`${label} apex`}
                      max={1}
                      min={0}
                      onChange={(next) => {
                        const nextOrigin: [number, number, number] = [
                          state.widgets.trim.cornerOrigin[0],
                          state.widgets.trim.cornerOrigin[1],
                          state.widgets.trim.cornerOrigin[2],
                        ];
                        nextOrigin[idx] = next;
                        viewport3dStore.setTrim({ cornerOrigin: nextOrigin });
                      }}
                      step={0.01}
                      value={state.widgets.trim.cornerOrigin[idx]}
                    />
                  ))}
                </>
              ) : null}
              {state.widgets.trim.mode !== "off" ? (
                <>
                  <TogglePreference
                    checked={state.widgets.trim.invert}
                    description="Flip which side of the cut remains visible."
                    id="fm-view-trim-invert"
                    label="Invert cutaway"
                    onCheckedChange={(invert) => viewport3dStore.setTrim({ invert })}
                  />
                  <TogglePreference
                    checked={state.widgets.trim.showCap}
                    description="Fill cut faces with solid magnetic texture or interior field values."
                    id="fm-view-trim-cap"
                    label="Interior cross-section cap"
                    onCheckedChange={(showCap) => viewport3dStore.setTrim({ showCap })}
                  />
                  <TogglePreference
                    checked={state.widgets.trim.showGuide}
                    description="Show translucent cut plane frame and drag handle."
                    id="fm-view-trim-guide"
                    label="Cut plane guide"
                    onCheckedChange={(showGuide) => viewport3dStore.setTrim({ showGuide })}
                  />
                </>
              ) : null}
            </SettingsGroup>

            <SettingsGroup
              onReset={() => viewport3dStore.resetDynamicCameraPeel()}
              resetLabel="Reset camera peel"
              title="Dynamic Camera Peel"
            >
              <TogglePreference
                checked={state.widgets.dynamicCameraPeel.enabled}
                description="Peel away nearest layers smoothly with a transparency gradient as the camera moves closer."
                id="fm-view-peel-enabled"
                label="Dynamic proximity peel"
                onCheckedChange={(enabled) => viewport3dStore.setDynamicCameraPeel({ enabled })}
              />
              <Choice
                disabled={!state.widgets.dynamicCameraPeel.enabled}
                id="fm-view-peel-scope"
                label="Peel scope"
                onChange={(value) => viewport3dStore.setDynamicCameraPeel({ scope: value as Viewport3DTrimScope })}
                options={[
                  ["scene", "Whole scene"],
                  ["selected", "Selected object"],
                ]}
                value={state.widgets.dynamicCameraPeel.scope}
              />
              <Choice
                disabled={!state.widgets.dynamicCameraPeel.enabled}
                id="fm-view-peel-mode"
                label="Peel shape"
                onChange={(value) => viewport3dStore.setDynamicCameraPeel({ mode: value as Viewport3DDynamicPeelMode })}
                options={[
                  ["depth-plane", "View plane"],
                  ["radial-sphere", "Radial lens"],
                ]}
                value={state.widgets.dynamicCameraPeel.mode}
              />
              <Choice
                disabled={!state.widgets.dynamicCameraPeel.enabled}
                id="fm-view-peel-style"
                label="Fade style"
                onChange={(value) => viewport3dStore.setDynamicCameraPeel({ style: value as Viewport3DDynamicPeelStyle })}
                options={[
                  ["alpha", "Smooth fade"],
                  ["dither", "Exact dither"],
                ]}
                value={state.widgets.dynamicCameraPeel.style}
              />
              <RangePreference
                disabled={!state.widgets.dynamicCameraPeel.enabled}
                id="fm-view-peel-depth"
                label="Peel depth reach"
                max={1.5}
                min={0}
                onChange={(depthFraction) => viewport3dStore.setDynamicCameraPeel({ depthFraction })}
                step={0.05}
                value={state.widgets.dynamicCameraPeel.depthFraction}
              />
              <RangePreference
                disabled={!state.widgets.dynamicCameraPeel.enabled}
                id="fm-view-peel-softness"
                label="Fade softness"
                max={1}
                min={0.05}
                onChange={(softnessFraction) => viewport3dStore.setDynamicCameraPeel({ softnessFraction })}
                step={0.05}
                value={state.widgets.dynamicCameraPeel.softnessFraction}
              />
              <TogglePreference
                checked={state.widgets.dynamicCameraPeel.highlightRim}
                description="Add a subtle luminous cue along the peeling front without tinting intact regions."
                disabled={!state.widgets.dynamicCameraPeel.enabled}
                id="fm-view-peel-rim"
                label="Fade edge highlight"
                onCheckedChange={(highlightRim) => viewport3dStore.setDynamicCameraPeel({ highlightRim })}
              />
            </SettingsGroup>

            <SettingsGroup title="Orientation aids">
              <TogglePreference
                description="Show the orientation cube in the viewport."
                id="fm-view-cube"
                label="View cube"
                onCheckedChange={(visible) => {
                  if (visible !== state.widgets.viewCubeVisible) viewport3dStore.toggleViewCube();
                }}
                checked={state.widgets.viewCubeVisible}
              />
              <Choice
                id="fm-view-hsl-reference"
                label="HSL reference"
                onChange={(value) => viewport3dStore.setHslReferenceMode(value as typeof state.widgets.hslReferenceMode)}
                options={[["auto", "Automatic"], ["on", "On"], ["off", "Off"]]}
                value={state.widgets.hslReferenceMode}
              />
            </SettingsGroup>
          </TabsContent>

          <TabsContent forceMount hidden={activeSection !== "appearance"} className="fm-viewport-3d-settings__panel pb-16" value="appearance">
            <SettingsGroup
              onReset={() => onCommand("viewport-3d.reset-appearance-background")}
              resetLabel="Reset backgrounds"
              title="Background"
            >
              <Choice
                id="fm-view-background"
                label="Background"
                onChange={(value) => viewport3dStore.setAppearance({ backgroundMode: value as typeof appearance.backgroundMode })}
                options={[["gradient", "Subtle gradient"], ["solid", "Solid"]]}
                value={appearance.backgroundMode}
              />
              <RangePreference
                disabled={appearance.backgroundMode === "solid"}
                id="fm-view-background-strength"
                label="Gradient strength"
                max={1}
                min={0}
                onChange={(backgroundStrength) => viewport3dStore.setAppearance({ backgroundStrength })}
                step={0.05}
                value={appearance.backgroundStrength}
              />
              {appearance.backgroundMode === "solid" ? (
                <p className="fm-viewport-3d-settings__help">
                  Gradient strength applies only with a gradient background.
                </p>
              ) : null}
              <p className="fm-viewport-3d-settings__help">
                Reset restores both the viewport and PNG backgrounds.
              </p>
            </SettingsGroup>

            <SettingsGroup
              onReset={() => onCommand("viewport-3d.reset-appearance-lighting")}
              resetLabel="Reset lighting"
              title="Geometry lighting"
            >
              <Choice
                id="fm-view-lighting"
                label="Geometry appearance"
                onChange={(value) => viewport3dStore.setAppearance({ lightingMode: value as typeof appearance.lightingMode })}
                options={[["studio", "Studio"], ["flat", "Flat"]]}
                value={appearance.lightingMode}
              />
              <Choice
                disabled={appearance.lightingMode === "flat"}
                id="fm-view-light-space"
                label="Lighting reference"
                onChange={(value) => viewport3dStore.setAppearance({ lightingSpace: value as typeof appearance.lightingSpace })}
                options={[["camera", "Follow camera"], ["world", "Lock to world"]]}
                value={appearance.lightingSpace}
              />
              <RangePreference
                disabled={appearance.lightingMode === "flat"}
                id="fm-view-light-strength"
                label="Light intensity"
                max={2}
                min={0}
                onChange={(lightingIntensity) => viewport3dStore.setAppearance({ lightingIntensity })}
                step={0.05}
                value={appearance.lightingIntensity}
              />

              <Accordion className="fm-viewport-3d-settings__advanced" collapsible type="single">
                <AccordionItem value="light-direction">
                  <AccordionTrigger>Advanced light direction</AccordionTrigger>
                  <AccordionContent>
                    <div className="fm-viewport-3d-settings__field-list">
                      <RangePreference
                        disabled={appearance.lightingMode === "flat"}
                        id="fm-view-light-azimuth"
                        label="Light azimuth (deg)"
                        max={180}
                        min={-180}
                        onChange={(lightingAzimuth) => viewport3dStore.setAppearance({ lightingAzimuth })}
                        step={1}
                        value={appearance.lightingAzimuth}
                      />
                      <RangePreference
                        disabled={appearance.lightingMode === "flat"}
                        id="fm-view-light-elevation"
                        label="Light elevation (deg)"
                        max={85}
                        min={-85}
                        onChange={(lightingElevation) => viewport3dStore.setAppearance({ lightingElevation })}
                        step={1}
                        value={appearance.lightingElevation}
                      />
                    </div>
                  </AccordionContent>
                </AccordionItem>
              </Accordion>
              {appearance.lightingMode === "flat" ? (
                <p className="fm-viewport-3d-settings__help">
                  Flat geometry uses unlit materials; studio light controls are inactive.
                </p>
              ) : null}
            </SettingsGroup>

            {appearance.renderMode === "presentation" ? (
              <SettingsGroup title="Presentation materials">
                <RangePreference
                  id="fm-view-roughness"
                  label="Surface roughness"
                  max={1}
                  min={0.05}
                  onChange={(materialRoughness) => viewport3dStore.setAppearance({ materialRoughness })}
                  step={0.05}
                  value={appearance.materialRoughness}
                />
                <RangePreference
                  id="fm-view-metalness"
                  label="Surface metalness"
                  max={1}
                  min={0}
                  onChange={(materialMetalness) => viewport3dStore.setAppearance({ materialMetalness })}
                  step={0.05}
                  value={appearance.materialMetalness}
                />
              </SettingsGroup>
            ) : null}
          </TabsContent>

          <TabsContent forceMount hidden={activeSection !== "quality"} className="fm-viewport-3d-settings__panel pb-16" value="quality">
            <SettingsGroup title="Quality and effects">
              <Viewport3DQualityControl
                isTemporaryCapture={isTemporaryCapture}
                onChange={(value) => viewport3dStore.setVisualProfile(value)}
                value={selectedQuality}
              />

              <TogglePreference
                description="Smooth polygon boundaries within the selected quality profile."
                id="fm-viewport-3d-effect-antialias"
                label="Anti-Aliasing"
                onCheckedChange={(enabled) => viewport3dStore.setEffectAntialias(enabled)}
                checked={state.widgets.effectAntialias}
              />
              <EffectStatus label="Anti-Aliasing" diagnostic={state.appearanceDiagnostics.antialias} />

              <TogglePreference
                description="Contact and crevice shading, including on field-colored surfaces in Presentation."
                id="fm-viewport-3d-effect-ambient-occlusion"
                label="Ambient occlusion"
                onCheckedChange={(enabled) => viewport3dStore.setEffectAmbientOcclusion(enabled)}
                checked={state.widgets.effectAmbientOcclusion}
              />
              <EffectStatus label="Ambient occlusion" diagnostic={state.appearanceDiagnostics.ambientOcclusion} />

              <TogglePreference
                description="Glow for Presentation geometry and field-colored surfaces. Scientific preserves exact field colors."
                id="fm-viewport-3d-effect-bloom"
                label="Bloom (Glow)"
                onCheckedChange={(enabled) => viewport3dStore.setEffectBloom(enabled)}
                checked={state.widgets.effectBloom}
              />
              <EffectStatus label="Bloom" diagnostic={state.appearanceDiagnostics.bloom} />

              <TogglePreference
                description={`Filtered shadows for Presentation geometry and field-colored surfaces. ${VIEWPORT_3D_QUALITY_PROFILE_LABELS["interactive-lite"]} does not render shadows.`}
                disabled={appearance.renderMode !== "presentation"}
                id="fm-view-shadows"
                label="Soft shadows"
                onCheckedChange={(softShadows) => viewport3dStore.setAppearance({ softShadows })}
                checked={appearance.softShadows}
              />
              <EffectStatus
                effective={
                  appearance.renderMode === "presentation" &&
                  appearance.softShadows &&
                  state.visualProfileId !== "interactive-lite"
                }
                label="Soft shadows"
                reason={
                  appearance.renderMode !== "presentation"
                    ? "Only active in Presentation mode"
                    : state.visualProfileId === "interactive-lite"
                      ? `Unavailable in ${VIEWPORT_3D_QUALITY_PROFILE_LABELS["interactive-lite"]} quality`
                      : null
                }
                requested={appearance.softShadows}
              />

              <Accordion className="fm-viewport-3d-settings__advanced" collapsible type="single">
                <AccordionItem value="ambient-occlusion">
                  <AccordionTrigger>Advanced ambient occlusion</AccordionTrigger>
                  <AccordionContent>
                    <div className="fm-viewport-3d-settings__field-list">
                      <RangePreference
                        disabled={!state.widgets.effectAmbientOcclusion}
                        id="fm-view-ao-intensity"
                        label="AO strength"
                        max={3}
                        min={0}
                        onChange={(aoIntensity) => viewport3dStore.setAppearance({ aoIntensity })}
                        step={0.1}
                        value={appearance.aoIntensity}
                      />
                      <RangePreference
                        disabled={!state.widgets.effectAmbientOcclusion}
                        id="fm-view-ao-radius"
                        label="AO radius (fraction of scene)"
                        max={0.1}
                        min={0.001}
                        onChange={(aoRadius) => viewport3dStore.setAppearance({ aoRadius })}
                        step={0.001}
                        value={appearance.aoRadius}
                      />
                    </div>
                  </AccordionContent>
                </AccordionItem>
              </Accordion>
            </SettingsGroup>

            <SettingsGroup title="FDM rendering">
              <Choice
                describedBy="fm-view-fdm-cell-limit-help"
                id="fm-view-fdm-cell-limit"
                label="FDM cell limit"
                onChange={(value) => viewport3dStore.setFdmCellBudget(
                  normalizeViewport3DFdmCellBudget(value === "auto" ? null : Number(value)),
                )}
                options={[["auto", "Auto"], ["75000", "75k"], ["150000", "150k"], ["300000", "300k"]]}
                value={state.widgets.fdmCellBudget === null ? "auto" : String(state.widgets.fdmCellBudget)}
              />
              <p className="fm-viewport-3d-settings__help" id="fm-view-fdm-cell-limit-help">
                Auto samples up to 150k cells, or keeps exact exterior grids up to 300k.
              </p>
            </SettingsGroup>
          </TabsContent>
    </Viewport3DInspectorTemplateShell>
  );
}

function EffectStatus({
  diagnostic,
  effective,
  label,
  reason,
  requested,
}: {
  diagnostic?: { effective: boolean; reason: string | null; requested: boolean };
  effective?: boolean;
  label: string;
  reason?: string | null;
  requested?: boolean;
}) {
  const resolvedRequested = diagnostic?.requested ?? requested ?? false;
  const resolvedEffective = diagnostic?.effective ?? effective ?? false;
  const resolvedReason = diagnostic?.reason ?? reason ?? null;
  const requestState = resolvedRequested ? "requested" : "not requested";
  const effectState = resolvedEffective ? "effective" : "inactive";
  return (
    <p className="fm-viewport-3d-settings__status" role="status">
      {label}: {requestState}, {effectState}{resolvedReason ? ` — ${resolvedReason}` : ""}.
    </p>
  );
}

function RangePreference({
  disabled = false,
  id,
  label,
  max,
  min,
  onChange,
  step,
  value,
}: {
  disabled?: boolean;
  id: string;
  label: string;
  max: number;
  min: number;
  onChange: (value: number) => void;
  step: number;
  value: number;
}) {
  const numberId = `${id}-number`;
  const labelId = `${id}-label`;
  const helpId = `${id}-range-help`;
  const errorId = `${id}-range-error`;
  const [draftOverride, setDraftOverride] = useState<string | null>(null);
  const [validationError, setValidationError] = useState<string | null>(null);
  const draft = draftOverride ?? formatPreferenceNumber(value);

  const commitDraft = (nextDraft: string) => {
    const trimmed = nextDraft.trim();
    const parsed = trimmed ? Number(trimmed) : Number.NaN;
    if (!Number.isFinite(parsed) || parsed < min || parsed > max) {
      setValidationError(`Enter a value from ${formatPreferenceNumber(min)} to ${formatPreferenceNumber(max)}.`);
      return;
    }
    setValidationError(null);
    setDraftOverride(null);
    onChange(parsed);
  };

  return (
    <div className="fm-viewport-3d-settings__range-field">
      <div className="fm-viewport-3d-settings__range-heading">
        <label className="fm-viewport-3d-settings__label" htmlFor={numberId} id={labelId}>
          {label}
        </label>
        <Input
          aria-describedby={validationError ? `${helpId} ${errorId}` : helpId}
          aria-invalid={validationError !== null}
          className="fm-viewport-3d-settings__number"
          disabled={disabled}
          id={numberId}
          inputMode="decimal"
          max={max}
          min={min}
          onBlur={(event) => {
            commitDraft(event.currentTarget.value);
          }}
          onChange={(event) => {
            setDraftOverride(event.currentTarget.value);
            setValidationError(null);
          }}
          onFocus={() => {
            setDraftOverride(formatPreferenceNumber(value));
          }}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === "Enter") {
              event.preventDefault();
              commitDraft(event.currentTarget.value);
            } else if (event.key === "Escape") {
              event.preventDefault();
              setDraftOverride(null);
              setValidationError(null);
            }
          }}
          step={step}
          type="number"
          value={draft}
        />
      </div>
      <Slider
        aria-labelledby={labelId}
        className="fm-viewport-3d-settings__slider"
        disabled={disabled}
        id={id}
        max={max}
        min={min}
        onValueChange={(values) => {
          const nextValue = values[0];
          if (nextValue === undefined || !Number.isFinite(nextValue) || nextValue < min || nextValue > max) return;
          setValidationError(null);
          setDraftOverride(null);
          onChange(nextValue);
        }}
        step={step}
        value={[value]}
        valueText={(nextValue) => formatPreferenceNumber(nextValue)}
      />
      <span className="fm-viewport-3d-settings__range-help" id={helpId}>
        {`Range ${formatPreferenceNumber(min)} to ${formatPreferenceNumber(max)}.`}
      </span>
      {validationError ? (
        <span className="fm-viewport-3d-settings__error" id={errorId} role="alert">
          {validationError}
        </span>
      ) : null}
    </div>
  );
}

function isViewport3DSettingsSection(value: string): value is Viewport3DSettingsSection {
  return SETTINGS_SECTIONS.some((section) => section.id === value);
}

function formatPreferenceNumber(value: number): string {
  return String(Number(value.toFixed(3)));
}
