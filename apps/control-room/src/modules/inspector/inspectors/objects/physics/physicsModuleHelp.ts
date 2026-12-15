export interface ModuleHelpContent {
  title: string;
  description: string;
  scope: string;
  storage: string;
  docsPage?: string;
  fields: readonly {
    id: string;
    label: string;
    unit?: string | null;
    description: string;
  }[];
}

const docsPage = "physics/interactions/magnetoelastic/index.html";

const magnetoelastic: ModuleHelpContent = {
  title: "Magnetoelastic coupling",
  description: "Couples magnetization and deformation in a ferromagnetic solid. Use a small-strain model for bidirectional coupling. Availability depends on the solver and stage.",
  scope: "Ferromagnetic object",
  storage: "Object interaction resource",
  docsPage,
  fields: [
    { id: "law_kind", label: "Coupling law", description: "Choose the material symmetry. The coefficients below refer to crystal axes. Each MJ/m³ in the editor is 10⁶ Pa in the model." },
    { id: "lambda_s", label: "Isotropic λₛ", unit: "1", description: "Saturation magnetostriction as a fractional length change. For 20 ppm enter 0.000020." },
    { id: "b1", label: "B₁", unit: "MJ/m³", description: "For cubic crystals B₁ couples to normal strains. For hexagonal crystals it acts in the basal plane, including xy shear." },
    { id: "b2", label: "B₂", unit: "MJ/m³", description: "For cubic crystals B₂ couples to shear. For hexagonal crystals it couples axial magnetization to basal dilation εxx + εyy." },
    { id: "b3_pa", label: "Hexagonal B₃", unit: "MJ/m³", description: "Couples axial magnetization to axial strain εzz." },
    { id: "b4_pa", label: "Hexagonal B₄", unit: "MJ/m³", description: "Couples to xz and yz shear involving the crystal c-axis." },
    { id: "anisotropy_reference", label: "Anisotropy reference", description: "Use stress-free for a relaxed crystal or clamped for a fixed-strain reference. This choice does not impose a mechanical boundary condition." },
    { id: "include_lattice_rotation", label: "Lattice rotation", description: "Accounts for the rotation of the anisotropy axes with the lattice." },
    { id: "include_barnett_gyromagnetic", label: "Barnett and Einstein–de Haas", description: "Includes the field due to lattice angular velocity and the reciprocal antisymmetric stress." },
    { id: "include_shape_rotation", label: "Surface tilt", description: "Uses the tangential change in the surface normal to account for the change in shape anisotropy." },
    { id: "shape_normal", label: "Reference normal", unit: "1", description: "Nonzero lab-frame vector normal to the undeformed surface. The direction is normalized on save." },
  ],
};

const elasticity: ModuleHelpContent = {
  title: "Elasticity",
  description: "Defines the mechanical properties of a magnetic or nonmagnetic solid. The stiffness matrix must be positive definite.",
  scope: "Solid object",
  storage: "Object interaction resource",
  docsPage,
  fields: [
    { id: "density_kg_m3", label: "Mass density", unit: "kg/m³", description: "Positive mass per unit reference volume. Together with stiffness it sets acoustic wave speeds." },
    { id: "symmetry", label: "Crystal symmetry", description: "Selects the independent stiffnesses. Isotropic materials use the Lamé constants λ and μ. μ is the shear modulus." },
    { id: "stiffness", label: "Stiffness Cᵢⱼ", unit: "GPa", description: "Voigt order is xx, yy, zz, yz, xz, xy with engineering shear strains. A general symmetric 6 × 6 matrix uses 21 upper-triangle entries in row order." },
    { id: "crystal_rotation_so3", label: "Crystal orientation", description: "Edit the crystal-to-lab rotation in Material. Its columns are orthonormal crystal axes expressed in lab coordinates, with determinant +1." },
    { id: "kinematics", label: "Strain measure", description: "Small strain uses the symmetric displacement gradient. Green–Lagrange strain includes its quadratic correction and vanishes for a rigid rotation." },
    { id: "constitutive_model", label: "Hyperelastic law", description: "Saint Venant–Kirchhoff uses quadratic strain energy in Green–Lagrange strain. The Neo-Hookean option requires isotropic elasticity." },
    { id: "damping", label: "Mechanical damping", description: "Mass damping η and Rayleigh α have units s⁻¹. Rayleigh β scales stiffness and has units s. Kelvin–Voigt viscosity acts on strain rate and has units Pa·s." },
    { id: "thermal_bath_enabled", label: "Phonon thermal bath", description: "Enables stochastic mechanical forcing. Check the study temperature, compatible dissipation and solver support separately from magnetic noise." },
    { id: "absorbing_boundary", label: "Elastic absorbing layer", description: "Select geometry and frame. Total and ramp widths are in nm. The ramp must fit inside the layer. Specify peak damping in s⁻¹ or a target reflection between zero and one. Measure actual reflection with a pulse." },
  ],
};

const piezoelectricity: ModuleHelpContent = {
  title: "Coupled piezoelectricity",
  description: "Relates electric fields to mechanical stress and strain to electric displacement. The same solid needs elasticity. Set the electrode conditions separately.",
  scope: "Elastic solid",
  storage: "Scene piezoelectric modules",
  docsPage,
  fields: [
    { id: "e_voigt_c_per_m2", label: "Piezoelectric stress tensor e", unit: "C/m²", description: "Rows are electric directions. Columns use xx, yy, zz, yz, xz, xy with engineering shear strains. Strain coefficients d in C/N require conversion." },
    { id: "epsilon_s_upper_f_per_m", label: "Clamped permittivity εˢ", unit: "F/m", description: "Six independent entries at fixed strain. The tensor must be positive definite. Relative display divides the absolute values by the vacuum permittivity." },
    { id: "free_charge_density_c_per_m3", label: "Free charge density", unit: "C/m³", description: "Signed volume charge within the solid. Electrode voltage is a separate boundary condition." },
    { id: "crystal_rotation_so3", label: "Crystal orientation", description: "Leave the override off to inherit the elastic orientation. If both rotations are explicit they must agree. Changing only this module does not rotate the elastic stiffness." },
  ],
};

export function mechanicsModuleHelp(kind: string): ModuleHelpContent | undefined {
  switch (kind) {
    case "magnetoelastic":
      return magnetoelastic;
    case "elasticity":
      return elasticity;
    case "piezoelectricity":
      return piezoelectricity;
    default:
      return undefined;
  }
}
