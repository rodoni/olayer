import { describe, expect, it } from "vitest";

import { normalizeLongitudeRadians, update3DPanLongitude } from "./longitude.js";

describe("normalizeLongitudeRadians", () => {
  it("keeps longitudes in [-π, π) when panning across the dateline", () => {
    expect(normalizeLongitudeRadians(Math.PI)).toBe(-Math.PI);
    expect(normalizeLongitudeRadians(-Math.PI)).toBe(-Math.PI);
    expect(normalizeLongitudeRadians(Math.PI + 0.25)).toBeCloseTo(-Math.PI + 0.25);
    expect(normalizeLongitudeRadians(-Math.PI - 0.25)).toBeCloseTo(Math.PI - 0.25);
  });

  it("normalizes repeated full-circle pan deltas", () => {
    expect(normalizeLongitudeRadians(4 * Math.PI + 0.25)).toBeCloseTo(0.25);
    expect(normalizeLongitudeRadians(-6 * Math.PI - 0.5)).toBeCloseTo(-0.5);
  });

  it("rejects non-finite input", () => {
    for (const longitude of [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY]) {
      expect(() => normalizeLongitudeRadians(longitude)).toThrowError(RangeError);
    }
  });

  it("updates the projection with the normalized center during a 3D dateline pan", () => {
    const updates: Array<readonly [number, number]> = [];
    const projection = {
      update_center: (latitude: number, longitude: number): void => {
        updates.push([latitude, longitude]);
      },
    };
    const latitude = (-40 * Math.PI) / 180;
    const longitude = update3DPanLongitude(latitude, Math.PI - 0.1, -0.25, projection);

    expect(longitude).toBeCloseTo(-Math.PI + 0.15);
    expect(updates).toEqual([[latitude, longitude]]);
  });
});
