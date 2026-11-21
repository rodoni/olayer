import type { ViewMode } from "../src/controller";

interface VisibleLayer {
  visible: boolean;
}

/** Keeps UI layer choices intact while excluding elevation meshes in flat mode. */
export function applyTerrainVisibility(
  viewMode: ViewMode,
  terrain: VisibleLayer | null,
  contours: VisibleLayer | null,
  terrainEnabled: boolean,
  contoursEnabled: boolean,
): void {
  const isPerspective = viewMode !== "2D";
  if (terrain) terrain.visible = isPerspective && terrainEnabled;
  if (contours) contours.visible = isPerspective && contoursEnabled;
}
