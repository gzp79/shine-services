import type { Scene, SceneContext } from './engine/scene';

type SceneClass = new (context: SceneContext) => Scene;
export type SceneFactory = (context: SceneContext) => Scene;

export interface SceneEntry {
    id: string; // '' = the shipped game
    title: string;
    // Loads the module on first use, so a fault while evaluating one scene's module cannot stop the others
    // and surfaces as a scene fault the host can show.
    load: () => Promise<SceneClass>;
}

// Single source of truth for selectable scenes. Add an experiment with one entry.
export const scenes: SceneEntry[] = [
    { id: '', title: 'Game', load: () => import('./game/game').then((m) => m.Game) },
    { id: 'hex-mesh', title: 'Hex Mesh', load: () => import('./experiments/hex-mesh/index').then((m) => m.HexMesh) },
    { id: 'cdt', title: 'CDT', load: () => import('./experiments/cdt/index').then((m) => m.Cdt) },
    {
        id: 'input-events',
        title: 'Input Events',
        load: () => import('./experiments/input-control/index').then((m) => m.InputControl)
    },
    {
        id: 'trilinear',
        title: 'Trilinear',
        load: () => import('./experiments/trilinear/index').then((m) => m.Trilinear)
    },
    {
        id: 'world-neighbors',
        title: 'World Neighbors',
        load: () => import('./experiments/world-neighbors/index').then((m) => m.WorldNeighbors)
    },
    {
        id: 'tile-chunk',
        title: 'Tile Chunk',
        load: () => import('./experiments/tile-chunk/index').then((m) => m.TileChunk)
    },
    {
        id: 'instanced-color-mesh',
        title: 'Instanced Color Mesh',
        load: () => import('./experiments/instanced-color-mesh/index').then((m) => m.InstancedColorMeshExp)
    },
    {
        id: 'asset-viewer',
        title: 'Asset Viewer',
        load: () => import('./experiments/asset-viewer/index').then((m) => m.AssetViewer)
    },
    {
        id: 'pixel-map',
        title: 'Pixel Map',
        load: () => import('./experiments/pixel-map/index').then((m) => m.PixelMapExperiment)
    }
];

const sceneById = new Map(scenes.map((s) => [s.id, s]));

// Loads the scene of an id (the game for an unknown id) and returns how to construct it.
export async function loadScene(id: string): Promise<SceneFactory> {
    const entry = sceneById.get(id) ?? sceneById.get('')!;
    const SceneType = await entry.load();
    return (context) => new SceneType(context);
}
