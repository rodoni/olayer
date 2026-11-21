import { describe, expect, it } from "vitest";
import { applyTerrainVisibility } from "./terrain_visibility";

describe("demo terrain visibility across projection transitions", () => {
  it("hides mesh and contours in 2D but restores selected layers in 2.5D and 3D", () => {
    const mesh = { visible: true };
    const contours = { visible: true };
    applyTerrainVisibility("2D", mesh, contours, true, true);
    expect([mesh.visible, contours.visible]).toEqual([false, false]);
    applyTerrainVisibility("2.5D", mesh, contours, true, true);
    expect([mesh.visible, contours.visible]).toEqual([true, true]);
    applyTerrainVisibility("3D", mesh, contours, true, true);
    expect([mesh.visible, contours.visible]).toEqual([true, true]);
  });

  it("preserves unchecked layer choices on perspective transitions", () => {
    const mesh = { visible: true };
    const contours = { visible: true };
    applyTerrainVisibility("2.5D", mesh, contours, false, true);
    expect([mesh.visible, contours.visible]).toEqual([false, true]);
    applyTerrainVisibility("3D", mesh, contours, true, false);
    expect([mesh.visible, contours.visible]).toEqual([true, false]);
  });
});
