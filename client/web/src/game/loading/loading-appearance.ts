import * as THREE from 'three';
import type Node from 'three/src/nodes/core/Node.js';
import {
    add,
    clamp,
    div,
    dot,
    floor,
    fract,
    fwidth,
    int,
    ivec2,
    mix,
    mod,
    mul,
    sin,
    smoothstep,
    split,
    sub,
    textureLoad,
    uniform,
    vec3,
    viewportSize,
    viewportUV
} from 'three/tsl';
import { MeshBasicNodeMaterial } from 'three/webgpu';

export interface LoadingVisual {
    readonly group: THREE.Group;
    resize(aspect: number): void;
    update(progress: number, dt: number): void;
    dispose(): void;
}

function hash2(x: Node<'float'>, y: Node<'float'>) {
    return fract(sin(add(mul(x, 127.1), mul(y, 311.7))).mul(43758.5453));
}

export interface LoadingImage {
    readonly width: number;
    readonly height: number;
    readonly frameCount: number;
    /** RGBA, 4 bytes per pixel, row-major, frame after frame. Alpha is the reveal progress of the pixel. */
    readonly pixels: Uint8Array;
}

function createLoadingTexture(image: LoadingImage): THREE.DataArrayTexture {
    const texture = new THREE.DataArrayTexture(image.pixels, image.width, image.height, image.frameCount);
    texture.format = THREE.RGBAFormat;
    texture.colorSpace = THREE.SRGBColorSpace;
    texture.magFilter = THREE.NearestFilter;
    texture.minFilter = THREE.NearestFilter;
    texture.generateMipmaps = false;
    texture.needsUpdate = true;
    return texture;
}

const ANIMATION_FPS = 12;

const FAINT_GRAY_LEVEL = 0.35;
const FAINT_GRAY_OPACITY = 0.18;
const GLOW_RADIUS = 0.2;
const GLOW_BOOST = 0.9;

function createSphereFieldMaterial(
    texture: THREE.DataArrayTexture,
    imageSize: THREE.Vector2,
    frameCount: number
): {
    material: MeshBasicNodeMaterial;
    setProgress(progress: number): void;
    setFrame(frame: number): void;
} {
    const progress = uniform(0, 'float');
    const frame = uniform(0, 'float');
    const sizeUniform = uniform(imageSize);
    const gridWidth = split(sizeUniform as unknown as Node<'vec2'>, 'x') as Node<'float'>;
    const gridHeight = split(sizeUniform as unknown as Node<'vec2'>, 'y') as Node<'float'>;
    const designAspect = div(gridWidth, gridHeight);
    const viewportAspect = div(viewportSize.x, viewportSize.y);
    const cropX = clamp(div(viewportAspect, designAspect), 0, 1);
    const cropY = clamp(div(designAspect, viewportAspect), 0, 1);
    const uvX = split(viewportUV as unknown as Node<'vec2'>, 'x') as Node<'float'>;
    const uvY = split(viewportUV as unknown as Node<'vec2'>, 'y') as Node<'float'>;
    const coveredX = add(mul(sub(uvX, 0.5), cropX), 0.5);
    const coveredY = add(mul(sub(uvY, 0.5), cropY), 0.5);
    const coordX = mul(coveredX, gridWidth);
    const coordY = mul(coveredY, gridHeight);
    const cellX = floor(coordX);
    const cellY = floor(coordY);
    const offsetX = sub(fract(coordX), 0.5);
    const offsetY = sub(fract(coordY), 0.5);
    const distanceCells = add(mul(offsetX, offsetX), mul(offsetY, offsetY)).sqrt();
    // Alpha channel stores the progress at which the disk turns from grayscale to color.
    const cell = ivec2(int(cellX), int(cellY));
    const frame0 = floor(frame);
    const texel0 = textureLoad(texture, cell).depth(int(frame0));
    const texel1 = textureLoad(texture, cell).depth(int(mod(add(frame0, 1), frameCount)));
    const texel = mix(texel0, texel1, fract(frame));
    const reveal = smoothstep(texel.a, add(texel.a, 0.04), progress);
    const brightness = dot(texel.rgb, vec3(0.299, 0.587, 0.114));

    // Revealed bright cells swell and overdrive their color to glow.
    const variation = hash2(add(cellX, 17.3), sub(cellY, 9.2));
    const radiusCells = add(add(mul(variation, 0.2), 0.22), mul(mul(brightness, reveal), GLOW_RADIUS));
    const edgeWidth = mul(fwidth(distanceCells), 0.5);
    const edge = smoothstep(sub(radiusCells, edgeWidth), add(radiusCells, edgeWidth), distanceCells).oneMinus();

    const gray = mul(brightness, FAINT_GRAY_LEVEL);
    const litColor = mul(texel.rgb, add(1, mul(mul(brightness, reveal), GLOW_BOOST)));
    const sphereColor = mix(vec3(gray, gray, gray), litColor, reveal);
    const fieldOpacity = mul(edge, mix(FAINT_GRAY_OPACITY, 1, reveal));

    const material = new MeshBasicNodeMaterial({ color: 0xffffff });
    material.colorNode = sphereColor;
    material.opacityNode = fieldOpacity;
    material.transparent = true;
    material.depthWrite = false;
    material.toneMapped = false;

    return {
        material,
        setProgress(value) {
            progress.value = value;
        },
        setFrame(value) {
            frame.value = value;
        }
    };
}

function roundedRectangle(width: number, height: number): THREE.ShapeGeometry {
    const radius = height / 2;
    const shape = new THREE.Shape();
    shape.moveTo(radius, 0);
    shape.absarc(radius, radius, radius, -Math.PI / 2, -Math.PI, true);
    shape.lineTo(0, height - radius);
    shape.absarc(radius, height - radius, radius, Math.PI, Math.PI / 2, true);
    shape.lineTo(width - radius, height);
    shape.absarc(width - radius, height - radius, radius, Math.PI / 2, 0, true);
    shape.lineTo(width, radius);
    shape.absarc(width - radius, radius, radius, 0, -Math.PI / 2, true);
    return new THREE.ShapeGeometry(shape);
}

function createProgressCounter(group: THREE.Group, y: number): { update(progress: number): void; dispose(): void } {
    const canvas = document.createElement('canvas');
    canvas.width = 256;
    canvas.height = 64;
    const context = canvas.getContext('2d')!;
    const texture = new THREE.CanvasTexture(canvas);
    texture.colorSpace = THREE.SRGBColorSpace;
    const material = new THREE.SpriteMaterial({ map: texture, transparent: true, depthTest: false, depthWrite: false });
    const counter = new THREE.Sprite(material);
    counter.position.set(0, y, 0.2);
    counter.scale.set(0.48, 0.12, 1);
    counter.renderOrder = 1;
    group.add(counter);

    let displayedPercent = -1;
    return {
        update(progress) {
            const percent = Math.round(progress * 100);
            if (percent === displayedPercent) return;
            displayedPercent = percent;

            context.clearRect(0, 0, canvas.width, canvas.height);
            context.font = '600 34px "Avenir Next", "Segoe UI", sans-serif';
            context.fillStyle = '#b8e6ff';
            context.textAlign = 'center';
            context.textBaseline = 'middle';
            context.shadowColor = 'rgba(31, 202, 255, 0.45)';
            context.shadowBlur = 12;
            context.fillText(`${percent}%`, canvas.width / 2, canvas.height / 2);
            texture.needsUpdate = true;
        },
        dispose() {
            texture.dispose();
            material.dispose();
        }
    };
}

export function createLoadingVisual(image: LoadingImage): LoadingVisual {
    const group = new THREE.Group();
    let time = 0;
    const texture = createLoadingTexture(image);
    const { material, setProgress, setFrame } = createSphereFieldMaterial(
        texture,
        new THREE.Vector2(image.width, image.height),
        image.frameCount
    );
    const geometry = new THREE.PlaneGeometry(2, 2);
    const field = new THREE.Mesh(geometry, material);
    field.frustumCulled = false;
    const backgroundMaterial = new THREE.MeshBasicMaterial({ color: '#03050c' });
    const background = new THREE.Mesh(geometry, backgroundMaterial);
    background.position.z = -0.1;

    const trackGeometry = roundedRectangle(1, 0.018);
    const trackMaterial = new THREE.MeshBasicMaterial({ color: 0x152641, transparent: true, opacity: 0.55 });
    const track = new THREE.Mesh(trackGeometry, trackMaterial);
    track.position.set(-0.5, -0.78, 0.14);

    const sliderMaterial = new THREE.MeshBasicMaterial({ color: 0x168bff, transparent: true, opacity: 0.82 });
    const sliderGeometry = roundedRectangle(1, 0.018);
    const slider = new THREE.Mesh(sliderGeometry, sliderMaterial);
    slider.position.set(-0.5, -0.78, 0.15);
    slider.scale.x = 0;

    const sliderGroup = new THREE.Group();
    sliderGroup.add(track, slider);
    const updateCounter = createProgressCounter(group, -0.9);
    group.add(background, sliderGroup, field);

    return {
        group,
        resize(aspect) {
            field.scale.x = aspect;
            background.scale.x = aspect;
            sliderGroup.scale.x = Math.min(1.35, aspect * 0.84);
            sliderGroup.position.x = 0;
        },
        update(progress, dt) {
            time += dt;
            setProgress(progress);
            setFrame((time * ANIMATION_FPS) % image.frameCount);
            updateCounter.update(progress);
            slider.scale.x = Math.max(progress, 0.001);
            slider.position.x = -0.5;
        },
        dispose() {
            updateCounter.dispose();
            geometry.dispose();
            material.dispose();
            texture.dispose();
            backgroundMaterial.dispose();
            trackGeometry.dispose();
            trackMaterial.dispose();
            sliderGeometry.dispose();
            sliderMaterial.dispose();
        }
    };
}
