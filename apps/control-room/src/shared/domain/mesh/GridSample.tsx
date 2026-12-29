export function GridSample({ fem }: { readonly fem: boolean }) {
  // Three visible faces of a unit cube, subdivided in local coordinates.
  const coordinates = [0, 6, 12, 18];
  return (
    <svg
      aria-hidden="true"
      className="fm-grid-sample"
      width="44"
      height="44"
      viewBox="0 0 44 44"
      fill="none"
      stroke="currentColor"
      strokeWidth="0.9"
      strokeLinejoin="round"
    >
      {["matrix(1 .5 -1 .5 22 3)", "matrix(1 .5 0 1 4 12)", "matrix(1 -.5 0 1 22 21)"].map(
        (transform) => (
          <g key={transform} transform={transform}>
            <rect width="18" height="18" fill="currentColor" fillOpacity=".08" />
            {coordinates.map((n) => (
              <path key={n} d={`M${n} 0v18 M0 ${n}h18`} />
            ))}
            {fem && <path d="M0 0l18 18 M6 0l12 12 M12 0l6 6 M0 6l12 12 M0 12l6 6" />}
          </g>
        ),
      )}
    </svg>
  );
}
