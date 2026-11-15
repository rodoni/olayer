/**
 * Normalizes longitude radians into the half-open interval `[-π, π)`.
 *
 * @param longitude - Finite longitude in radians; values may be outside one turn.
 * @returns The equivalent longitude in `[-π, π)`.
 * @throws {RangeError} If `longitude` is not finite.
 *
 * @example
 * ```ts
 * normalizeLongitudeRadians(Math.PI + 0.25); // -Math.PI + 0.25
 * ```
 */
export function normalizeLongitudeRadians(longitude: number): number {
  if (!Number.isFinite(longitude)) {
    throw new RangeError("Longitude must be finite");
  }

  const fullTurn = 2 * Math.PI;
  return ((longitude + Math.PI) % fullTurn + fullTurn) % fullTurn - Math.PI;
}

interface ProjectionCenterUpdater {
  update_center(latitude: number, longitude: number): void;
}

/**
 * Applies one 3D orbit-pan delta and updates the projection with the normalized center.
 *
 * @param centerLatitude - Current camera latitude in radians.
 * @param centerLongitude - Current camera longitude in radians.
 * @param longitudeOffset - Pointer-drag longitude offset to subtract, in radians.
 * @param projection - Projection whose camera center must stay synchronized.
 * @returns The normalized longitude assigned to the camera center.
 * @throws {RangeError} If the latitude or resulting longitude is not finite.
 *
 * @example
 * ```ts
 * const longitude = update3DPanLongitude(0, Math.PI - 0.1, -0.25, projection);
 * // longitude is in [-π, π), and the projection received the same value.
 * ```
 */
export function update3DPanLongitude(
  centerLatitude: number,
  centerLongitude: number,
  longitudeOffset: number,
  projection: ProjectionCenterUpdater,
): number {
  if (!Number.isFinite(centerLatitude)) {
    throw new RangeError("Latitude must be finite");
  }

  const nextLongitude = normalizeLongitudeRadians(centerLongitude - longitudeOffset);
  projection.update_center(centerLatitude, nextLongitude);
  return nextLongitude;
}
