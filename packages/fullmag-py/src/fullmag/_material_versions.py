"""Scoped read-only access to published material versions and the built-in 10-material library."""
from __future__ import annotations

from collections.abc import Iterable, Iterator, Mapping
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass
from types import MappingProxyType
from typing import TYPE_CHECKING, Any, Literal

from fullmag.runtime.material_assets import _source, _version_key

if TYPE_CHECKING:
    from fullmag.model.mechanics import (
        ElasticMaterial,
        Elasticity,
        MagnetoelasticCoupling,
        MagnetoelasticMaterial,
    )
    from fullmag.model.structure import Material


class MaterialVersionLookupError(LookupError):
    """The bound catalog has no material with this dotted key."""

    def __init__(self, family: str, version: str) -> None:
        self.key = f"{family}.{version}"
        super().__init__(f"Published material version {self.key!r} was not found in the bound catalog")


class MaterialCatalogUnavailableError(MaterialVersionLookupError):
    """The managed catalog could not be loaded for this run."""

    def __init__(self, family: str, version: str) -> None:
        self.key = f"{family}.{version}"
        LookupError.__init__(self, f"The shared material catalog is unavailable for {self.key!r}")


@dataclass(frozen=True, slots=True, eq=False)
class PublishedMaterialVersion:
    """Read-only published or built-in material selected through ``fm.materials``."""

    family: str
    version: str
    display_name: str
    archived: bool
    _source: Mapping[str, Any]

    @property
    def material_class(self) -> Literal["ferromagnet", "magnetoelastic", "elastic_solid"]:
        return self._source.get("material_class", "ferromagnet")

    @property
    def properties(self) -> Mapping[str, Any]:
        return self._source["properties"]

    @property
    def Ms(self) -> float | None:
        return self._source["properties"].get("Ms")

    @property
    def Aex(self) -> float | None:
        return self._source["properties"].get("Aex")

    @property
    def alpha(self) -> float | None:
        return self._source["properties"].get("alpha")

    @property
    def Dind(self) -> float | None:
        return self._source["properties"].get("Dind")

    @property
    def Dbulk(self) -> float | None:
        return self._source["properties"].get("Dbulk")

    @property
    def rho(self) -> float | None:
        return self._source["properties"].get("density_kg_m3")

    @property
    def elastic_symmetry(self) -> str | None:
        return self._source["properties"].get("elastic_symmetry")

    def to_magnetic_material(self) -> Material:
        from fullmag.model.structure import Material

        if self.material_class == "elastic_solid":
            raise ValueError(
                f"Cannot convert elastic_solid material {self.display_name!r} to a magnetic Material"
            )
        props = self._source["properties"]
        ms = props.get("Ms")
        aex = props.get("Aex")
        alpha = props.get("alpha")
        if ms is None or aex is None or alpha is None:
            raise ValueError(
                f"Published material {self.display_name!r} is missing required magnetic constants (Ms, Aex, alpha)"
            )
        return Material(
            name=self.display_name,
            Ms=float(ms),
            A=float(aex),
            alpha=float(alpha),
            Dind=float(props["Dind"]) if props.get("Dind") is not None else None,
            Dbulk=float(props["Dbulk"]) if props.get("Dbulk") is not None else None,
        )

    def to_elasticity(self) -> Elasticity:
        from fullmag.model.mechanics import elasticity_from_catalog_properties

        if self.material_class == "ferromagnet":
            raise ValueError(
                f"Ferromagnet material {self.display_name!r} does not define elastic properties"
            )
        return elasticity_from_catalog_properties(self._source["properties"])

    def to_coupling(self) -> MagnetoelasticCoupling:
        from fullmag.model.mechanics import coupling_from_catalog_properties

        if self.material_class != "magnetoelastic":
            raise ValueError(
                f"Material {self.display_name!r} (material_class={self.material_class!r}) "
                "does not define magnetoelastic coupling"
            )
        return coupling_from_catalog_properties(self.display_name, self._source["properties"])

    def to_material(self) -> Material | MagnetoelasticMaterial | ElasticMaterial:
        from fullmag.model.mechanics import ElasticMaterial, MagnetoelasticMaterial

        if self.material_class == "ferromagnet":
            return self.to_magnetic_material()
        if self.material_class == "elastic_solid":
            return ElasticMaterial.from_catalog_properties(
                self.display_name,
                self._source["properties"],
            )
        return MagnetoelasticMaterial.from_catalog_properties(
            self.display_name,
            self._source["properties"],
        )

    def _copy_source(self) -> dict[str, Any]:
        source = self._source
        copied: dict[str, Any] = {
            **source,
            "properties": dict(source["properties"]),
            "references": [dict(reference) for reference in source["references"]],
        }
        if "version" in source and source["version"] is not None:
            copied["version"] = dict(source["version"])
        return copied


def _make_builtin_entry(
    *,
    family: str,
    display_name: str,
    material_class: Literal["ferromagnet", "magnetoelastic", "elastic_solid"],
    properties: dict[str, Any],
    references: list[dict[str, Any]],
) -> PublishedMaterialVersion:
    raw_source: dict[str, Any] = {
        "catalog_id": f"builtin:{family}",
        "catalog_revision": 1,
        "name": display_name,
        "kind": "builtin",
        "properties": properties,
        "references": references,
    }
    if material_class != "ferromagnet":
        raw_source["material_class"] = material_class
    validated = _source(raw_source, f"builtin material {family!r}")
    validated["properties"] = MappingProxyType(validated["properties"])
    validated["references"] = tuple(MappingProxyType(ref) for ref in validated["references"])
    return PublishedMaterialVersion(
        family=family,
        version="v1",
        display_name=display_name,
        archived=False,
        _source=MappingProxyType(validated),
    )


def _build_builtin_catalog() -> Mapping[str, PublishedMaterialVersion]:
    """Verified 10-entry built-in material catalog (Section 4 of locked spec)."""
    entries = (
        _make_builtin_entry(
            family="permalloy",
            display_name="Permalloy Ni80Fe20",
            material_class="magnetoelastic",
            properties={
                "Ms": 8.0e5,
                "Aex": 1.3e-11,
                "alpha": 0.01,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 8700.0,
                "elastic_symmetry": "isotropic",
                "youngs_modulus_pa": 200.0e9,
                "poissons_ratio": 0.30,
                "magnetoelastic_kind": "isotropic",
                "lambda_s": 1.0e-6,
                "anisotropy_reference": "stress_free",
                "include_lattice_rotation": True,
            },
            references=[
                {"label": "Reference", "url": "https://doi.org/10.1063/1.3072096", "citation": None},
                {
                    "label": "Elastic & magnetoelastic reference (Klokholm & Aboaf)",
                    "url": "https://doi.org/10.1063/1.328971",
                    "citation": None,
                },
            ],
        ),
        _make_builtin_entry(
            family="cofeb",
            display_name="CoFeB",
            material_class="magnetoelastic",
            properties={
                "Ms": 1.0e6,
                "Aex": 1.5e-11,
                "alpha": 0.008,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 7700.0,
                "elastic_symmetry": "isotropic",
                "youngs_modulus_pa": 160.0e9,
                "poissons_ratio": 0.30,
                "magnetoelastic_kind": "isotropic",
                "lambda_s": 30.0e-6,
                "anisotropy_reference": "stress_free",
                "include_lattice_rotation": True,
            },
            references=[
                {"label": "Reference", "url": "https://doi.org/10.1063/1.2711781", "citation": None},
                {
                    "label": "Elastic & magnetoelastic reference (Gueye et al.)",
                    "url": "https://doi.org/10.1063/1.4893157",
                    "citation": None,
                },
            ],
        ),
        _make_builtin_entry(
            family="yig",
            display_name="YIG",
            material_class="magnetoelastic",
            properties={
                "Ms": 1.4e5,
                "Aex": 3.7e-12,
                "alpha": 1.0e-4,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 5170.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 269.0e9,
                "c12_pa": 107.7e9,
                "c44_pa": 76.4e9,
                "magnetoelastic_kind": "cubic",
                "b1_j_m3": 0.348e6,
                "b2_j_m3": 0.696e6,
                "anisotropy_reference": "stress_free",
                "include_lattice_rotation": True,
            },
            references=[
                {"label": "Reference", "url": "https://doi.org/10.1109/TMAG.1988.194098", "citation": None},
                {
                    "label": "Elastic & magnetoelastic reference (Clark & Strakna, J. Appl. Phys. 32, 1172, 1961)",
                    "url": "https://doi.org/10.1063/1.1736184",
                    "citation": None,
                },
            ],
        ),
        _make_builtin_entry(
            family="nickel",
            display_name="Ni",
            material_class="magnetoelastic",
            properties={
                "Ms": 4.85e5,
                "Aex": 8.0e-12,
                "alpha": 0.03,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 8908.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 254.0e9,
                "c12_pa": 155.0e9,
                "c44_pa": 122.0e9,
                "magnetoelastic_kind": "cubic",
                "b1_j_m3": 6.831e6,
                "b2_j_m3": 8.784e6,
                "anisotropy_reference": "stress_free",
                "include_lattice_rotation": True,
            },
            references=[
                {"label": "Reference", "url": "https://doi.org/10.1103/RevModPhys.17.15", "citation": None},
                {
                    "label": "Elastic reference (Alers et al.)",
                    "url": "https://doi.org/10.1016/0022-3697(60)90125-6",
                    "citation": None,
                },
                {
                    "label": "Magnetoelastic reference (Lee)",
                    "url": "https://doi.org/10.1088/0034-4885/18/1/305",
                    "citation": None,
                },
            ],
        ),
        _make_builtin_entry(
            family="iron",
            display_name="Fe",
            material_class="magnetoelastic",
            properties={
                "Ms": 1.7e6,
                "Aex": 2.1e-11,
                "alpha": 0.002,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 7874.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 231.4e9,
                "c12_pa": 134.7e9,
                "c44_pa": 116.4e9,
                "magnetoelastic_kind": "cubic",
                "b1_j_m3": -3.43e6,
                "b2_j_m3": 7.83e6,
                "anisotropy_reference": "stress_free",
                "include_lattice_rotation": True,
            },
            references=[
                {"label": "Reference", "url": "https://doi.org/10.1063/1.1724669", "citation": None},
                {
                    "label": "Elastic reference (Rayne & Chandrasekhar)",
                    "url": "https://doi.org/10.1103/PhysRev.122.1714",
                    "citation": None,
                },
                {
                    "label": "Magnetoelastic reference (Sander)",
                    "url": "https://doi.org/10.1088/0034-4885/62/5/204",
                    "citation": None,
                },
            ],
        ),
        _make_builtin_entry(
            family="ggg",
            display_name="GGG (Gd3Ga5O12)",
            material_class="elastic_solid",
            properties={
                "Ms": None,
                "Aex": None,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 7080.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 285.7e9,
                "c12_pa": 114.9e9,
                "c44_pa": 90.2e9,
            },
            references=[
                {
                    "label": "Elastic constants (Graham & Chang)",
                    "url": "https://doi.org/10.1063/1.1659195",
                    "citation": None,
                },
            ],
        ),
        _make_builtin_entry(
            family="sio2",
            display_name="Fused Silica (SiO2)",
            material_class="elastic_solid",
            properties={
                "Ms": None,
                "Aex": None,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 2200.0,
                "elastic_symmetry": "isotropic",
                "youngs_modulus_pa": 73.0e9,
                "poissons_ratio": 0.17,
            },
            references=[
                {
                    "label": "Elastic constants (Royer & Dieulesaint)",
                    "url": "https://doi.org/10.1007/978-3-662-06938-7",
                    "citation": None,
                },
            ],
        ),
        _make_builtin_entry(
            family="silicon",
            display_name="Silicon (Si)",
            material_class="elastic_solid",
            properties={
                "Ms": None,
                "Aex": None,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 2329.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 165.7e9,
                "c12_pa": 63.9e9,
                "c44_pa": 79.6e9,
            },
            references=[
                {
                    "label": "Elastic constants (Hopcroft, Nix & Kenny)",
                    "url": "https://doi.org/10.1109/JMEMS.2009.2039697",
                    "citation": None,
                },
            ],
        ),
        _make_builtin_entry(
            family="aluminum",
            display_name="Aluminum (Al)",
            material_class="elastic_solid",
            properties={
                "Ms": None,
                "Aex": None,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 2700.0,
                "elastic_symmetry": "isotropic",
                "youngs_modulus_pa": 70.0e9,
                "poissons_ratio": 0.35,
            },
            references=[
                {
                    "label": "Elastic constants (Ledbetter & Naimon)",
                    "url": "https://doi.org/10.1063/1.3253150",
                    "citation": None,
                },
            ],
        ),
        _make_builtin_entry(
            family="yz_linbo3",
            display_name="Lithium Niobate (YZ-LiNbO3)",
            material_class="elastic_solid",
            properties={
                "Ms": None,
                "Aex": None,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 4647.0,
                "elastic_symmetry": "trigonal_3m",
                "c11_pa": 203.0e9,
                "c12_pa": 53.0e9,
                "c13_pa": 75.0e9,
                "c14_pa": 9.0e9,
                "c33_pa": 245.0e9,
                "c44_pa": 60.0e9,
            },
            references=[
                {
                    "label": "Elastic constants (Warner, Onoe & Coquin, J. Acoust. Soc. Am. 42, 1223, 1967)",
                    "url": "https://doi.org/10.1121/1.1910709",
                    "citation": None,
                },
            ],
        ),
    )
    return MappingProxyType({entry.family: entry for entry in entries})


_BUILTIN_CATALOG: Mapping[str, PublishedMaterialVersion] = _build_builtin_catalog()


_catalog: ContextVar[Mapping[tuple[str, str], PublishedMaterialVersion] | None] = ContextVar(
    "fullmag_material_catalog", default=MappingProxyType({})
)


@contextmanager
def _bind_unavailable_catalog() -> Iterator[None]:
    token = _catalog.set(None)
    try:
        yield
    finally:
        _catalog.reset(token)


@contextmanager
def _bind_catalog(versions: Iterable[Mapping[str, object]]) -> Iterator[None]:
    snapshot: dict[tuple[str, str], PublishedMaterialVersion] = {}
    for entry in versions:
        if not isinstance(entry, Mapping):
            raise ValueError("published material version must be an object")
        source = _source(entry.get("source"), "published material source")
        if "version" not in source:
            raise ValueError("published material source requires a version key")
        identity = source["version"]
        key = (identity["family"], identity["version"])
        if key in snapshot:
            raise ValueError(f"duplicate published material version {key[0]}.{key[1]}")
        display_name = entry.get("display_name")
        archived = entry.get("archived")
        if not isinstance(display_name, str) or not display_name.strip() or len(display_name) > 240:
            raise ValueError(f"invalid published material display name for {key[0]}.{key[1]}")
        if not isinstance(archived, bool):
            raise ValueError(f"invalid published material archive state for {key[0]}.{key[1]}")
        source["version"] = MappingProxyType(identity)
        source["properties"] = MappingProxyType(source["properties"])
        source["references"] = tuple(MappingProxyType(reference) for reference in source["references"])
        snapshot[key] = PublishedMaterialVersion(*key, display_name, archived, MappingProxyType(source))
    token = _catalog.set(MappingProxyType(snapshot))
    try:
        yield
    finally:
        _catalog.reset(token)


class _BuiltinMaterialsNamespace:
    """Direct read-only access to the 10 verified built-in materials (``fm.materials.builtins.<name>``)."""

    __slots__ = ()

    def __getattr__(self, name: str) -> PublishedMaterialVersion:
        if name.startswith("_"):
            raise AttributeError(name)
        family = _version_key(name, "builtin material family")
        catalog = _catalog.get()
        if catalog is None:
            raise MaterialCatalogUnavailableError("builtins", family)
        entry = _BUILTIN_CATALOG.get(family)
        if entry is None:
            raise MaterialVersionLookupError("builtins", family)
        return entry

    def __dir__(self) -> list[str]:
        return sorted(_BUILTIN_CATALOG.keys())


@dataclass(frozen=True, slots=True)
class _MaterialFamily:
    _key: str

    def __getattr__(self, name: str) -> PublishedMaterialVersion:
        if name.startswith("_"):
            raise AttributeError(name)
        version = _version_key(name, "material version")
        catalog = _catalog.get()
        if catalog is None:
            raise MaterialCatalogUnavailableError(self._key, version)
        # User-published SQLite snapshot versions always take precedence.
        if (self._key, version) in catalog:
            return catalog[self._key, version]
        # Fall back to the verified 10-material built-in library for .v1.
        if version == "v1" and self._key in _BUILTIN_CATALOG:
            return _BUILTIN_CATALOG[self._key]
        raise MaterialVersionLookupError(self._key, version) from None


class _MaterialCatalog:
    """Read-only namespace of published materials, keyed by family and version.

    ``fm.materials.<family>.<version>`` checks user-published versions first,
    then falls back to the 10 verified built-in materials for ``<family>.v1``.
    Built-in entries are also accessible via ``fm.materials.builtins.<family>``.
    """

    __slots__ = ()
    builtins = _BuiltinMaterialsNamespace()

    def __getattr__(self, name: str) -> _MaterialFamily:
        if name.startswith("_"):
            raise AttributeError(name)
        return _MaterialFamily(_version_key(name, "material family"))


materials = _MaterialCatalog()
