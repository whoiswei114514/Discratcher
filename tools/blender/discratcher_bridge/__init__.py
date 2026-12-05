# SPDX-License-Identifier: GPL-3.0-or-later
# Discratcher Bridge — single-file Blender 4.0–4.5+ add-on for exporting
# 3D models (GLB), transparent renders, and frame sequences to Discratcher.

bl_info = {
    "name": "Discratcher Bridge",
    "author": "whoiswei114514",
    "version": (1, 0, 0),
    "blender": (4, 0, 0),
    "location": "View3D > Sidebar > Discratcher",
    "description": "Send 3D models, viewport renders, and animation sequences to Discratcher",
    "doc_url": "https://github.com/whoiswei114514/discratcher-blender-bridge",
    "tracker_url": "https://github.com/whoiswei114514/discratcher-blender-bridge/issues",
    "category": "Import-Export",
}

import json
import math
import os
import re
import shutil
import tempfile
import time
import urllib.error
import urllib.request

import bpy
from bpy.app.handlers import persistent
from mathutils import Matrix, Vector


DEFAULT_BRIDGE_URL = "http://127.0.0.1:47821"
_DISCOVER_TIMER_PENDING = False
_IS_EXPORTING = False
_DIRTY_SINCE = 0.0
_LAST_VIEW_SIG = None
_LAST_FRAME = None
_SYNC_COUNT = 0
_TRACKED_ID_TYPES = (
    bpy.types.Object,
    bpy.types.Mesh,
    bpy.types.Material,
    bpy.types.Camera,
    bpy.types.Light,
    bpy.types.Action,
    bpy.types.NodeTree,
    bpy.types.Image,
    bpy.types.Collection,
)

# Scoring keywords for Smart Shader Fixer (toon / anime / PBR node trees)
_POS_KEYWORDS = (
    "diffuse",
    "albedo",
    "base",
    "color",
    "face",
    "hair",
    "body",
    "cloth",
    "tex",
    "main",
)
_NEG_KEYWORDS = (
    "normal",
    "nrm",
    "bump",
    "rough",
    "metal",
    "ilm",
    "lightmap",
    "shadow",
    "ramp",
    "mask",
    "matcap",
    "ao",
    "spec",
)
_TARGET_INPUT_NAMES = {
    "base color",
    "base_color",
    "basecolor",
    "color",
    "diffuse",
    "maintex",
    "main_tex",
    "albedo",
}
_AO_BOUNDARY_RE = re.compile(r"(?:^|[^a-z0-9])ao(?:$|[^a-z0-9])")


# ---------------------------------------------------------------------------
# Bridge discovery & HTTP helpers
# ---------------------------------------------------------------------------

def _bridge_json_candidates():
    """Return candidate paths for Discratcher's bridge.json across OSes."""
    paths = []
    appdata = os.environ.get("APPDATA")
    if appdata:
        paths.append(os.path.join(appdata, "dev.popcornboom.discratcher", "bridge.json"))
    home = os.path.expanduser("~")
    xdg_data = os.environ.get("XDG_DATA_HOME") or os.path.join(home, ".local", "share")
    paths.append(os.path.join(xdg_data, "dev.popcornboom.discratcher", "bridge.json"))
    xdg_cfg = os.environ.get("XDG_CONFIG_HOME") or os.path.join(home, ".config")
    paths.append(os.path.join(xdg_cfg, "dev.popcornboom.discratcher", "bridge.json"))
    paths.append(
        os.path.join(
            home,
            "Library",
            "Application Support",
            "dev.popcornboom.discratcher",
            "bridge.json",
        )
    )
    return paths


def discover_bridge_url():
    """Read port from bridge.json if present; fallback to default localhost URL."""
    for path in _bridge_json_candidates():
        if not os.path.isfile(path):
            continue
        try:
            with open(path, "r", encoding="utf-8") as fh:
                data = json.load(fh)
            port = int(data.get("port", 0))
            if 1 <= port <= 65535:
                return f"http://127.0.0.1:{port}"
        except Exception:
            pass
    return DEFAULT_BRIDGE_URL


def resolve_bridge_url(props):
    """Return active bridge URL, preferring bridge.json unless user customized URL."""
    current = (props.bridge_url or "").strip().rstrip("/")
    discovered = discover_bridge_url()
    if not current or current == DEFAULT_BRIDGE_URL:
        return discovered
    return current


def _schedule_url_sync():
    """Safely sync scene.discratcher_bridge.bridge_url outside Panel.draw()."""
    global _DISCOVER_TIMER_PENDING
    if _DISCOVER_TIMER_PENDING:
        return
    _DISCOVER_TIMER_PENDING = True

    def _apply():
        global _DISCOVER_TIMER_PENDING
        _DISCOVER_TIMER_PENDING = False
        try:
            discovered = discover_bridge_url()
            for scene in bpy.data.scenes:
                props = getattr(scene, "discratcher_bridge", None)
                if props is None:
                    continue
                cur = (props.bridge_url or "").strip().rstrip("/")
                if not cur or cur == DEFAULT_BRIDGE_URL:
                    if cur != discovered:
                        props.bridge_url = discovered
        except Exception:
            pass
        return None

    try:
        bpy.app.timers.register(_apply, first_interval=0.05)
    except Exception:
        _DISCOVER_TIMER_PENDING = False


def _http_json(url, payload=None, timeout=10.0):
    """Send GET (payload is None) or POST JSON request and return decoded JSON dict."""
    headers = {"Accept": "application/json"}
    data = None
    method = "GET"
    if payload is not None:
        method = "POST"
        headers["Content-Type"] = "application/json"
        data = json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
            return json.loads(raw) if raw.strip() else {"ok": True}
    except urllib.error.HTTPError as err:
        body = ""
        try:
            body = err.read().decode("utf-8", errors="replace")
        except Exception:
            pass
        raise RuntimeError(f"HTTP {err.code}: {body or err.reason}") from err
    except urllib.error.URLError as err:
        raise RuntimeError(
            f"Cannot reach Discratcher ({url}): {err.reason}. Is Discratcher running?"
        ) from err


def _safe_name(name):
    cleaned = re.sub(r"[^A-Za-z0-9._-]+", "_", (name or "").strip()).strip("._-")
    return cleaned or "blender_export"


def _derive_base_name(context, targets):
    if bpy.data.filepath:
        stem = os.path.splitext(os.path.basename(bpy.data.filepath))[0]
        if stem:
            return stem
    active = context.view_layer.objects.active
    if active and active.type == "MESH":
        return active.name
    if targets:
        return targets[0].name
    return "blender_export"


# ---------------------------------------------------------------------------
# Target collection & bounding helpers
# ---------------------------------------------------------------------------

def collect_target_meshes(context, scope):
    """Collect target MESH objects without mutating scene visibility/selection."""
    scene = context.scene
    if scope == "VISIBLE":
        objs = [o for o in context.visible_objects if o.type == "MESH"]
        if not objs:
            objs = [o for o in scene.objects if o.type == "MESH" and o.visible_get()]
        if not objs:
            objs = [o for o in context.selected_objects if o.type == "MESH"]
    else:
        objs = [o for o in context.selected_objects if o.type == "MESH"]
        if not objs:
            active = context.view_layer.objects.active
            if active is not None and active.type == "MESH":
                objs = [active]
        if not objs:
            objs = [o for o in context.visible_objects if o.type == "MESH"]
    if not objs:
        objs = [o for o in scene.objects if o.type == "MESH"]
    return objs


def compute_world_bounds(objects, depsgraph=None):
    """Compute world-space (bb_min, bb_max) across objects."""
    pts = []
    for obj in objects:
        src = obj.evaluated_get(depsgraph) if depsgraph is not None else obj
        mw = src.matrix_world
        for corner in src.bound_box:
            pts.append(mw @ Vector(corner))
    if not pts:
        return Vector((-1.0, -1.0, -1.0)), Vector((1.0, 1.0, 1.0))
    xs = [p.x for p in pts]
    ys = [p.y for p in pts]
    zs = [p.z for p in pts]
    return Vector((min(xs), min(ys), min(zs))), Vector((max(xs), max(ys), max(zs)))


# ---------------------------------------------------------------------------
# Smart Shader Fixer & Optional Cycles Baker
# ---------------------------------------------------------------------------

def _is_standard_principled_material(mat):
    """Return True if material already uses TexImage -> Principled.Base Color -> Output."""
    if not mat or not mat.use_nodes or mat.node_tree is None:
        return False
    nt = mat.node_tree
    outputs = [n for n in nt.nodes if n.type == "OUTPUT_MATERIAL"]
    active_out = next((n for n in outputs if getattr(n, "is_active_output", False)), None)
    if active_out is None and outputs:
        active_out = outputs[0]
    if active_out is None:
        return False
    surf = active_out.inputs.get("Surface")
    if not surf or not surf.is_linked:
        return False
    bsdf = surf.links[0].from_node
    if bsdf is None or bsdf.type != "BSDF_PRINCIPLED":
        return False
    bc = bsdf.inputs.get("Base Color")
    if not bc or not bc.is_linked:
        return False
    tex = bc.links[0].from_node
    return tex is not None and tex.type == "TEX_IMAGE" and tex.image is not None


def _score_texture_candidate(tex_node, linked_to_color):
    """Score a ShaderNodeTexImage candidate for diffuse/albedo likelihood."""
    img = tex_node.image
    hay_parts = [
        img.name or "",
        os.path.basename(img.filepath or ""),
        tex_node.label or "",
        tex_node.name or "",
    ]
    hay = " ".join(hay_parts).lower()
    score = 0
    for kw in _POS_KEYWORDS:
        if kw in hay:
            score += 10
    for kw in _NEG_KEYWORDS:
        if kw == "ao":
            if _AO_BOUNDARY_RE.search(hay):
                score -= 25
        elif kw in hay:
            score -= 25
    if linked_to_color:
        score += 5
    w = int(img.size[0]) if len(img.size) >= 2 else 0
    h = int(img.size[1]) if len(img.size) >= 2 else 0
    return (score, w * h)


def _trace_uv_map_name(tex_node, group_stack):
    """Walk upstream from TexImage.Vector (including Group Input) to find UVMap name."""
    vec_sock = tex_node.inputs.get("Vector")
    if not vec_sock or not vec_sock.is_linked:
        return ""
    cur_node = vec_sock.links[0].from_node
    cur_sock = vec_sock.links[0].from_socket
    stack = list(group_stack)
    visited = set()
    for _ in range(16):
        if cur_node is None:
            return ""
        key = (id(cur_node), getattr(cur_sock, "name", ""))
        if key in visited:
            return ""
        visited.add(key)
        if cur_node.type == "UVMAP":
            return getattr(cur_node, "uv_map", "") or ""
        if cur_node.type == "GROUP_INPUT" and stack:
            parent_group_node = stack.pop()
            gin = parent_group_node.inputs.get(cur_sock.name)
            if gin and gin.is_linked:
                cur_node = gin.links[0].from_node
                cur_sock = gin.links[0].from_socket
                continue
            return ""
        # Follow first vector-like input (e.g. Mapping node)
        next_link = None
        for inp in cur_node.inputs:
            if inp.is_linked and inp.type in ("VECTOR", "VALUE", "RGBA"):
                next_link = inp.links[0]
                break
        if next_link is None:
            return ""
        cur_node = next_link.from_node
        cur_sock = next_link.from_socket
    return ""


def _collect_texture_candidates(node_tree, visited_trees, group_stack, color_input_hint=False):
    """Recursively collect (score_tuple, tex_node, uv_map_name) across node_tree & NodeGroups."""
    if node_tree is None or id(node_tree) in visited_trees:
        return []
    visited_trees.add(id(node_tree))

    # Build quick map of nodes directly feeding color-like inputs in this tree
    color_fed_nodes = set()
    for node in node_tree.nodes:
        for inp in node.inputs:
            if not inp.is_linked:
                continue
            iname = (inp.name or "").strip().lower()
            is_color_sock = iname in _TARGET_INPUT_NAMES or (
                color_input_hint and node.type == "GROUP_OUTPUT"
            )
            if is_color_sock:
                for lnk in inp.links:
                    color_fed_nodes.add(lnk.from_node)

    results = []
    for node in node_tree.nodes:
        if node.type == "TEX_IMAGE" and node.image is not None:
            linked_color = node in color_fed_nodes
            score = _score_texture_candidate(node, linked_color)
            uv_name = _trace_uv_map_name(node, group_stack)
            results.append((score, node, uv_name))
        elif node.type == "GROUP" and node.node_tree is not None:
            # Check if this group node itself feeds a color-like socket
            grp_color_hint = node in color_fed_nodes
            if not grp_color_hint:
                for out in node.outputs:
                    if out.is_linked:
                        for lnk in out.links:
                            if (lnk.to_socket.name or "").strip().lower() in _TARGET_INPUT_NAMES:
                                grp_color_hint = True
                                break
            results.extend(
                _collect_texture_candidates(
                    node.node_tree,
                    visited_trees,
                    group_stack + [node],
                    color_input_hint=grp_color_hint,
                )
            )
    return results


def _material_uses_procedural_or_vcol(mat):
    """Heuristic: check if material relies on procedural nodes, node groups, or vertex colors."""
    if not mat or not mat.use_nodes or mat.node_tree is None:
        return False
    procedural_types = {
        "TEX_NOISE",
        "TEX_VORONOI",
        "TEX_WAVE",
        "TEX_MUSGRAVE",
        "TEX_MAGIC",
        "TEX_CHECKER",
        "TEX_GRADIENT",
        "TEX_BRICK",
        "ATTRIBUTE",
        "VERTEX_COLOR",
        "VALTORGB",
        "MIX",
        "MIX_RGB",
        "SHADER_TO_RGB",
        "GROUP",
        "AMBIENT_OCCLUSION",
        "NEW_GEOMETRY",
        "LAYER_WEIGHT",
        "FRESNEL",
    }
    for n in mat.node_tree.nodes:
        if n.type in procedural_types:
            return True
    return False


def _rebuild_principled_material(mat, image, uv_map_name=""):
    """Replace mat.node_tree with clean TexImage -> Principled BSDF -> Material Output."""
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()

    out = nt.nodes.new("ShaderNodeOutputMaterial")
    out.location = (360, 0)

    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    bsdf.location = (60, 0)
    if "Roughness" in bsdf.inputs:
        bsdf.inputs["Roughness"].default_value = 1.0
    if "Metallic" in bsdf.inputs:
        bsdf.inputs["Metallic"].default_value = 0.0

    tex = nt.nodes.new("ShaderNodeTexImage")
    tex.location = (-260, 0)
    tex.image = image

    if image is not None and image.packed_file is None and image.source == "GENERATED":
        try:
            image.pack()
        except Exception:
            pass

    if uv_map_name:
        uv = nt.nodes.new("ShaderNodeUVMap")
        uv.location = (-480, 0)
        uv.uv_map = uv_map_name
        nt.links.new(uv.outputs["UV"], tex.inputs["Vector"])

    nt.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
    nt.links.new(bsdf.outputs["BSDF"], out.inputs["Surface"])


def _ensure_uv_layer(context, temp_obj):
    """Ensure temp_obj's mesh has at least one UV layer for baking."""
    mesh = temp_obj.data
    if mesh.uv_layers:
        return mesh.uv_layers.active.name if mesh.uv_layers.active else mesh.uv_layers[0].name
    if not mesh.polygons:
        return ""
    uv_layer = mesh.uv_layers.new(name="UVMap")
    mesh.uv_layers.active = uv_layer
    # Simple smart project on temp object only
    prev_active = context.view_layer.objects.active
    prev_sel = list(context.selected_objects)
    try:
        for o in prev_sel:
            o.select_set(False)
        temp_obj.select_set(True)
        context.view_layer.objects.active = temp_obj
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_all(action="SELECT")
        bpy.ops.uv.smart_project(angle_limit=math.radians(66.0), island_margin=0.02)
        bpy.ops.object.mode_set(mode="OBJECT")
    except Exception:
        try:
            if context.mode != "OBJECT":
                bpy.ops.object.mode_set(mode="OBJECT")
        except Exception:
            pass
    finally:
        for o in context.selected_objects:
            o.select_set(False)
        for o in prev_sel:
            try:
                o.select_set(True)
            except Exception:
                pass
        context.view_layer.objects.active = prev_active
    return uv_layer.name


def _image_has_nonzero_pixels(img):
    """Check quickly whether baked image contains non-black RGB data."""
    try:
        px = img.pixels
        n = len(px)
        if n < 4:
            return False
        step = max(4, (n // 4096) * 4)
        for i in range(0, n - 3, step):
            if px[i] > 0.004 or px[i + 1] > 0.004 or px[i + 2] > 0.004:
                return True
        return False
    except Exception:
        return True


def _material_prefers_emit_bake(mat):
    """Return True if Material Output.Surface is driven by Emission or non-BSDF Group."""
    if not mat or not mat.use_nodes or mat.node_tree is None:
        return False
    outputs = [n for n in mat.node_tree.nodes if n.type == "OUTPUT_MATERIAL"]
    out = next((n for n in outputs if getattr(n, "is_active_output", False)), None) or (
        outputs[0] if outputs else None
    )
    if out is None:
        return False
    surf = out.inputs.get("Surface")
    if not surf or not surf.is_linked:
        return False
    src = surf.links[0].from_node
    return src is not None and src.type in ("EMISSION", "GROUP", "MIX_SHADER", "ADD_SHADER")


def _bake_material_on_temp_obj(context, temp_obj, mat, bake_size, created_images):
    """Bake mat on temp_obj using Cycles CPU and return packed Image (or None)."""
    scene = context.scene
    if not temp_obj.data.polygons:
        return None
    _ensure_uv_layer(context, temp_obj)
    if not temp_obj.data.uv_layers:
        return None

    img = bpy.data.images.new(
        name=f"__discratcher_bake_{len(created_images)}",
        width=bake_size,
        height=bake_size,
        alpha=False,
    )
    created_images.append(img)

    mat.use_nodes = True
    nt = mat.node_tree
    bake_tex = nt.nodes.new("ShaderNodeTexImage")
    bake_tex.image = img
    for n in nt.nodes:
        n.select = False
    bake_tex.select = True
    nt.nodes.active = bake_tex

    prev_engine = scene.render.engine
    prev_device = scene.cycles.device if hasattr(scene, "cycles") else "CPU"
    prev_samples = scene.cycles.samples if hasattr(scene, "cycles") else 16
    prev_denoise = scene.cycles.use_denoising if hasattr(scene, "cycles") else False
    bake_cfg = scene.render.bake
    prev_direct = bake_cfg.use_pass_direct
    prev_indirect = bake_cfg.use_pass_indirect
    prev_color = bake_cfg.use_pass_color
    prev_s2a = bake_cfg.use_selected_to_active
    prev_active = context.view_layer.objects.active
    prev_sel = list(context.selected_objects)

    try:
        scene.render.engine = "CYCLES"
        scene.cycles.device = "CPU"
        scene.cycles.samples = 4
        scene.cycles.use_denoising = False
        bake_cfg.use_selected_to_active = False

        for o in prev_sel:
            o.select_set(False)
        temp_obj.select_set(True)
        context.view_layer.objects.active = temp_obj

        if _material_prefers_emit_bake(mat):
            try:
                bpy.ops.object.bake(type="EMIT")
                if _image_has_nonzero_pixels(img):
                    img.pack()
                    return img
            except Exception:
                pass

        bake_cfg.use_pass_direct = False
        bake_cfg.use_pass_indirect = False
        bake_cfg.use_pass_color = True
        bpy.ops.object.bake(type="DIFFUSE", pass_filter={"COLOR"})
        if not _image_has_nonzero_pixels(img):
            try:
                bpy.ops.object.bake(type="EMIT")
            except Exception:
                pass
        img.pack()
        return img
    except Exception:
        return None
    finally:
        for o in context.selected_objects:
            o.select_set(False)
        for o in prev_sel:
            try:
                o.select_set(True)
            except Exception:
                pass
        context.view_layer.objects.active = prev_active
        bake_cfg.use_pass_direct = prev_direct
        bake_cfg.use_pass_indirect = prev_indirect
        bake_cfg.use_pass_color = prev_color
        bake_cfg.use_selected_to_active = prev_s2a
        if hasattr(scene, "cycles"):
            scene.cycles.use_denoising = prev_denoise
            scene.cycles.samples = prev_samples
            scene.cycles.device = prev_device
        scene.render.engine = prev_engine


def _process_temp_materials(
    context,
    temp_obj,
    mat_cache,
    fix_custom_shaders,
    bake_materials,
    bake_size,
    created_mats,
    created_images,
):
    """Duplicate and optionally fix/bake materials on temp_obj without touching originals."""
    mesh = temp_obj.data
    active_uv = mesh.uv_layers.active.name if mesh.uv_layers.active else ""

    for slot_idx, orig_mat in enumerate(list(mesh.materials)):
        if orig_mat is None:
            continue
        if orig_mat in mat_cache:
            mesh.materials[slot_idx] = mat_cache[orig_mat]
            continue

        mat_copy = orig_mat.copy()
        created_mats.append(mat_copy)
        mat_cache[orig_mat] = mat_copy
        mesh.materials[slot_idx] = mat_copy

        if _is_standard_principled_material(mat_copy):
            continue

        has_proc = _material_uses_procedural_or_vcol(mat_copy) or bool(mesh.color_attributes)
        candidates = (
            _collect_texture_candidates(mat_copy.node_tree, set(), [])
            if (mat_copy.use_nodes and mat_copy.node_tree is not None)
            else []
        )
        candidates.sort(key=lambda item: item[0], reverse=True)
        best_tex = candidates[0][1] if candidates else None
        best_uv = candidates[0][2] if candidates else ""

        if bake_materials and (best_tex is None or has_proc):
            baked_img = _bake_material_on_temp_obj(
                context, temp_obj, mat_copy, bake_size, created_images
            )
            if baked_img is not None:
                uv_name = mesh.uv_layers.active.name if mesh.uv_layers.active else active_uv
                _rebuild_principled_material(mat_copy, baked_img, uv_name)
                continue

        if fix_custom_shaders:
            if best_tex is not None and best_tex.image is not None:
                _rebuild_principled_material(
                    mat_copy, best_tex.image, best_uv or active_uv
                )
            elif mat_copy.use_nodes or mesh.color_attributes:
                # No image texture found: bake procedural / vertex color fallback
                baked_img = _bake_material_on_temp_obj(
                    context, temp_obj, mat_copy, bake_size, created_images
                )
                if baked_img is not None:
                    uv_name = mesh.uv_layers.active.name if mesh.uv_layers.active else active_uv
                    _rebuild_principled_material(mat_copy, baked_img, uv_name)


# ---------------------------------------------------------------------------
# Rigid motion sampling
# ---------------------------------------------------------------------------

def _sample_rigid_motion(context, targets, orientation, frame_start, frame_end):
    """Sample active object's world transform across 25 frames into Discratcher Motion dict."""
    scene = context.scene
    active = context.view_layer.objects.active
    if active is None or active not in targets:
        active = targets[0]

    num_samples = 25
    mid_idx = num_samples // 2  # 12 -> t = 0.5
    mats = []
    depsgraph = None

    if frame_end <= frame_start:
        frame_end = frame_start

    mid_frame = frame_start + (frame_end - frame_start) * (mid_idx / (num_samples - 1))
    max_extent = 1.0

    for i in range(num_samples):
        f = frame_start + (frame_end - frame_start) * (i / (num_samples - 1))
        scene.frame_set(int(f), subframe=f - int(f))
        context.view_layer.update()
        mats.append(active.matrix_world.copy())
        if i == mid_idx:
            depsgraph = context.evaluated_depsgraph_get()
            bb_min, bb_max = compute_world_bounds(targets, depsgraph=depsgraph)
            ext = bb_max - bb_min
            max_extent = max(float(ext.x), float(ext.y), float(ext.z), 1e-6)

    scale_to_mm = 24.0 / max_extent
    if orientation == "FRONT_TO_VIEWER":
        c_mat = Matrix(
            (
                (1.0, 0.0, 0.0, 0.0),
                (0.0, 0.0, 1.0, 0.0),
                (0.0, -1.0, 0.0, 0.0),
                (0.0, 0.0, 0.0, 1.0),
            )
        )
    else:
        c_mat = Matrix.Identity(4)
    c_inv = c_mat.inverted()

    m_mid = mats[mid_idx]
    m_mid_lin_inv = m_mid.to_3x3().inverted_safe()
    m_mid_pos = m_mid.to_translation()

    samples = []
    for m_t in mats:
        rel_lin = m_t.to_3x3() @ m_mid_lin_inv
        rel_t = m_t.to_translation() - m_mid_pos
        r_t = rel_lin.to_4x4()
        r_t.translation = rel_t

        s_t = c_mat @ r_t @ c_inv
        s_t[0][3] *= scale_to_mm
        s_t[1][3] *= scale_to_mm
        s_t[2][3] *= scale_to_mm
        samples.append([float(s_t[r][c]) for r in range(4) for c in range(4)])

    return {
        "preset": "custom",
        "matrix": [],
        "vars": [],
        "samples": samples,
    }, mid_frame


# ---------------------------------------------------------------------------
# Non-destructive GLB Export
# ---------------------------------------------------------------------------

def export_glb_non_destructive(
    context,
    targets,
    glb_path,
    orientation="FRONT_TO_VIEWER",
    fix_custom_shaders=True,
    bake_materials=False,
    bake_size=1024,
    export_rigid_motion=False,
    frame_start=None,
    frame_end=None,
):
    """Duplicate targets into temp collection, fix/bake shaders, export GLB, cleanup."""
    scene = context.scene
    prev_frame = scene.frame_current
    prev_subframe = scene.frame_subframe
    prev_active = context.view_layer.objects.active
    prev_sel = list(context.selected_objects)

    temp_col = None
    temp_objs = []
    temp_meshes = []
    temp_mats = []
    created_images = []
    mat_cache = {}
    motion = None

    try:
        if export_rigid_motion:
            f0 = scene.frame_start if frame_start is None else frame_start
            f1 = scene.frame_end if frame_end is None else frame_end
            motion, mid_frame = _sample_rigid_motion(context, targets, orientation, f0, f1)
            scene.frame_set(int(mid_frame), subframe=mid_frame - int(mid_frame))
            context.view_layer.update()

        depsgraph = context.evaluated_depsgraph_get()
        temp_col = bpy.data.collections.new("__discratcher_export_tmp")
        scene.collection.children.link(temp_col)

        for orig in targets:
            eval_obj = orig.evaluated_get(depsgraph)
            mesh_copy = bpy.data.meshes.new_from_object(
                eval_obj, preserve_all_data_layers=True, depsgraph=depsgraph
            )
            temp_meshes.append(mesh_copy)
            obj_copy = bpy.data.objects.new(orig.name, mesh_copy)
            obj_copy.matrix_world = orig.matrix_world.copy()
            temp_col.objects.link(obj_copy)
            temp_objs.append(obj_copy)

            if fix_custom_shaders or bake_materials:
                _process_temp_materials(
                    context,
                    obj_copy,
                    mat_cache,
                    fix_custom_shaders,
                    bake_materials,
                    bake_size,
                    temp_mats,
                    created_images,
                )

        for o in list(context.selected_objects):
            o.select_set(False)
        for o in temp_objs:
            o.select_set(True)
        context.view_layer.objects.active = temp_objs[0]

        rna_props = bpy.ops.export_scene.gltf.get_rna_type().properties
        allowed = set(rna_props.keys())
        img_fmt = "AUTO"
        if "export_image_format" in rna_props:
            enum_ids = {item.identifier for item in rna_props["export_image_format"].enum_items}
            if "PNG" in enum_ids:
                img_fmt = "PNG"
            elif "AUTO" in enum_ids:
                img_fmt = "AUTO"
            elif enum_ids:
                img_fmt = next(iter(enum_ids))
        raw_kwargs = {
            "filepath": glb_path,
            "export_format": "GLB",
            "use_selection": True,
            "export_apply": True,
            "export_yup": (orientation == "FRONT_TO_VIEWER"),
            "export_materials": "EXPORT",
            "export_texcoords": True,
            "export_normals": True,
            "export_image_format": img_fmt,
            "export_draco_mesh_compression_enable": False,
            "export_animations": False,
        }
        kwargs = {k: v for k, v in raw_kwargs.items() if k in allowed}
        bpy.ops.export_scene.gltf(**kwargs)
        return motion
    finally:
        for o in list(context.selected_objects):
            try:
                o.select_set(False)
            except Exception:
                pass
        for o in prev_sel:
            try:
                o.select_set(True)
            except Exception:
                pass
        try:
            context.view_layer.objects.active = prev_active
        except Exception:
            pass

        for o in temp_objs:
            try:
                bpy.data.objects.remove(o, do_unlink=True)
            except Exception:
                pass
        if temp_col is not None:
            try:
                scene.collection.children.unlink(temp_col)
            except Exception:
                pass
            try:
                bpy.data.collections.remove(temp_col)
            except Exception:
                pass
        for m in temp_meshes:
            try:
                bpy.data.meshes.remove(m)
            except Exception:
                pass
        for mat in temp_mats:
            try:
                bpy.data.materials.remove(mat)
            except Exception:
                pass
        for img in created_images:
            try:
                bpy.data.images.remove(img)
            except Exception:
                pass

        try:
            scene.frame_set(prev_frame, subframe=prev_subframe)
        except Exception:
            pass


# ---------------------------------------------------------------------------
# Camera resolution & Transparent PNG Render
# ---------------------------------------------------------------------------

def _find_view3d_space(context):
    area = getattr(context, "area", None)
    if area and area.type == "VIEW_3D" and area.spaces:
        return area.spaces[0]
    wm = getattr(context, "window_manager", None)
    if wm:
        for win in wm.windows:
            scr = win.screen
            if scr:
                for a in scr.areas:
                    if a.type == "VIEW_3D" and a.spaces:
                        return a.spaces[0]
    return None


def _create_auto_front_camera(context, targets):
    """Create a temporary camera framing targets from -Y (looking +Y, Z up) or +Z."""
    depsgraph = context.evaluated_depsgraph_get()
    bb_min, bb_max = compute_world_bounds(targets, depsgraph=depsgraph)
    center = (bb_min + bb_max) * 0.5
    ext = bb_max - bb_min

    # If flat in XY (like a top-facing relief), frame from +Z looking -Z; else -Y -> +Y
    if ext.z < 0.15 * max(ext.x, ext.y, 1e-4) and ext.y > ext.z * 2.0:
        view_dir = Vector((0.0, 0.0, -1.0))
        width, height, depth = max(ext.x, 1e-4), max(ext.y, 1e-4), max(ext.z, 1e-4)
    else:
        view_dir = Vector((0.0, 1.0, 0.0))
        width, height, depth = max(ext.x, 1e-4), max(ext.z, 1e-4), max(ext.y, 1e-4)

    cam_data = bpy.data.cameras.new(name="__discratcher_auto_cam")
    cam_data.type = "PERSP"
    cam_data.lens = 50.0
    cam_data.sensor_width = 36.0
    half_fov = math.atan(cam_data.sensor_width / (2.0 * cam_data.lens))
    half_span = max(width, height) * 0.5
    dist = (half_span / max(math.tan(half_fov), 1e-4)) * 1.35 + depth * 0.5
    dist = max(dist, 0.2)
    cam_data.clip_start = max(0.001, dist * 0.01)
    cam_data.clip_end = max(1000.0, dist * 20.0)

    cam_obj = bpy.data.objects.new(name="__discratcher_auto_cam", object_data=cam_data)
    context.scene.collection.objects.link(cam_obj)
    cam_obj.location = center - view_dir * dist
    cam_obj.rotation_euler = view_dir.to_track_quat("-Z", "Y").to_euler()
    return cam_obj, cam_data


def _resolve_render_camera(context, targets, camera_source):
    """Return (cam_obj, temp_cam_obj, temp_cam_data) per camera_source."""
    scene = context.scene
    if camera_source == "VIEWPORT" and not bpy.app.background:
        space = _find_view3d_space(context)
        if space is not None and space.region_3d is not None:
            rv3d = space.region_3d
            if rv3d.view_perspective == "CAMERA" and scene.camera is not None:
                return scene.camera, None, None
            cam_data = bpy.data.cameras.new(name="__discratcher_vp_cam")
            cam_data.sensor_width = 36.0
            cam_data.clip_start = space.clip_start
            cam_data.clip_end = space.clip_end
            if rv3d.view_perspective == "ORTHO":
                cam_data.type = "ORTHO"
                cam_data.ortho_scale = rv3d.view_distance * (36.0 / max(space.lens, 1.0))
            else:
                cam_data.type = "PERSP"
                cam_data.lens = space.lens
            cam_obj = bpy.data.objects.new(name="__discratcher_vp_cam", object_data=cam_data)
            scene.collection.objects.link(cam_obj)
            cam_obj.matrix_world = rv3d.view_matrix.inverted()
            return cam_obj, cam_obj, cam_data

    if camera_source == "CAMERA" and scene.camera is not None:
        return scene.camera, None, None

    if camera_source == "VIEWPORT" and scene.camera is not None and bpy.app.background:
        return scene.camera, None, None

    cam_obj, cam_data = _create_auto_front_camera(context, targets)
    return cam_obj, cam_obj, cam_data


def _render_with_fallback(scene):
    """Render scene, falling back to Cycles CPU / Workbench only if EEVEE Next fails."""
    try:
        bpy.ops.render.render(write_still=True)
        return
    except RuntimeError as eevee_err:
        if scene.render.engine != "BLENDER_EEVEE_NEXT":
            raise eevee_err
        try:
            scene.render.engine = "CYCLES"
            if hasattr(scene, "cycles"):
                scene.cycles.device = "CPU"
                scene.cycles.samples = 16
            bpy.ops.render.render(write_still=True)
        except RuntimeError:
            scene.render.engine = "BLENDER_WORKBENCH"
            bpy.ops.render.render(write_still=True)


def render_transparent_frames(context, targets, camera_source, size, out_paths, frame_numbers=None):
    """Render one or more transparent RGBA PNGs while restoring all scene/render state."""
    scene = context.scene
    render = scene.render
    img_cfg = render.image_settings
    view_cfg = scene.view_settings

    saved = {
        "camera": scene.camera,
        "res_x": render.resolution_x,
        "res_y": render.resolution_y,
        "res_pct": render.resolution_percentage,
        "file_format": img_cfg.file_format,
        "color_mode": img_cfg.color_mode,
        "film_transparent": render.film_transparent,
        "filepath": render.filepath,
        "view_transform": view_cfg.view_transform,
        "frame_current": scene.frame_current,
        "frame_subframe": scene.frame_subframe,
        "engine": render.engine,
        "cycles_samples": scene.cycles.samples if hasattr(scene, "cycles") else None,
        "cycles_device": scene.cycles.device if hasattr(scene, "cycles") else None,
    }

    temp_cam_obj = None
    temp_cam_data = None
    try:
        cam_obj, temp_cam_obj, temp_cam_data = _resolve_render_camera(
            context, targets, camera_source
        )
        scene.camera = cam_obj
        render.resolution_x = int(size)
        render.resolution_y = int(size)
        render.resolution_percentage = 100
        img_cfg.file_format = "PNG"
        img_cfg.color_mode = "RGBA"
        render.film_transparent = True

        for idx, out_path in enumerate(out_paths):
            if frame_numbers is not None:
                f = frame_numbers[idx]
                scene.frame_set(int(f), subframe=f - int(f))
            render.filepath = out_path
            _render_with_fallback(scene)
    finally:
        if temp_cam_obj is not None:
            try:
                bpy.data.objects.remove(temp_cam_obj, do_unlink=True)
            except Exception:
                pass
        if temp_cam_data is not None:
            try:
                bpy.data.cameras.remove(temp_cam_data)
            except Exception:
                pass

        scene.camera = saved["camera"]
        render.resolution_x = saved["res_x"]
        render.resolution_y = saved["res_y"]
        render.resolution_percentage = saved["res_pct"]
        img_cfg.file_format = saved["file_format"]
        img_cfg.color_mode = saved["color_mode"]
        render.film_transparent = saved["film_transparent"]
        render.filepath = saved["filepath"]
        try:
            view_cfg.view_transform = saved["view_transform"]
        except Exception:
            pass
        render.engine = saved["engine"]
        if saved["cycles_samples"] is not None and hasattr(scene, "cycles"):
            scene.cycles.samples = saved["cycles_samples"]
        if saved["cycles_device"] is not None and hasattr(scene, "cycles"):
            scene.cycles.device = saved["cycles_device"]
        try:
            scene.frame_set(saved["frame_current"], subframe=saved["frame_subframe"])
        except Exception:
            pass


# ---------------------------------------------------------------------------
# PropertyGroup
# ---------------------------------------------------------------------------

class DiscratcherBridgeSettings(bpy.types.PropertyGroup):
    bridge_url: bpy.props.StringProperty(
        name="Bridge URL / 桥接地址",
        description="Discratcher local HTTP bridge URL",
        default=DEFAULT_BRIDGE_URL,
    )
    status_text: bpy.props.StringProperty(
        name="Status / 状态",
        description="Last connection or export status",
        default="",
    )
    target_scope: bpy.props.EnumProperty(
        name="Target Scope / 对象范围",
        items=[
            ("SELECTED", "Selected / 选中对象", "Export selected mesh objects"),
            ("VISIBLE", "Visible / 可见对象", "Export all visible mesh objects"),
        ],
        default="SELECTED",
    )
    orientation: bpy.props.EnumProperty(
        name="Orientation / 朝向",
        items=[
            ("FRONT_TO_VIEWER", "Front to Viewer / 正面朝向观察者", "glTF Y-up (+Z toward viewer)"),
            ("Z_UP", "Z Up / 保持 Z 朝上", "Keep Blender Z-up coordinates"),
        ],
        default="FRONT_TO_VIEWER",
    )
    fix_custom_shaders: bpy.props.BoolProperty(
        name="Fix Custom Shaders / 自动修复卡通材质",
        description="Extract primary albedo texture from NodeGroups / toon shaders into Principled BSDF",
        default=True,
    )
    bake_materials: bpy.props.BoolProperty(
        name="Bake Materials / 烘焙材质贴图",
        description="Bake procedural or vertex-color shaders via Cycles CPU before export",
        default=False,
    )
    bake_size: bpy.props.IntProperty(
        name="Bake Size / 烘焙分辨率",
        default=1024,
        min=256,
        max=2048,
    )
    model_colour: bpy.props.BoolProperty(
        name="Colour Mode / 彩色光栅",
        description="Import model in colour mode in Discratcher",
        default=False,
    )
    export_rigid_motion: bpy.props.BoolProperty(
        name="Export Rigid Motion / 导出刚体动画",
        description="Sample active object transform across 25 frames for Discratcher transform mode",
        default=False,
    )
    camera_source: bpy.props.EnumProperty(
        name="Camera Source / 视角来源",
        items=[
            ("VIEWPORT", "Viewport / 当前视口", "Render from active 3D viewport perspective"),
            ("CAMERA", "Scene Camera / 场景相机", "Render from active scene camera"),
            ("AUTO_FRONT", "Auto Front / 自动正面框选", "Frame target objects from front"),
        ],
        default="VIEWPORT",
    )
    render_size: bpy.props.IntProperty(
        name="Render Size / 渲染尺寸",
        default=1024,
        min=256,
        max=2048,
    )
    seq_use_scene_range: bpy.props.BoolProperty(
        name="Use Scene Range / 使用场景帧范围",
        default=True,
    )
    seq_frame_start: bpy.props.IntProperty(
        name="Start Frame / 起始帧",
        default=1,
    )
    seq_frame_end: bpy.props.IntProperty(
        name="End Frame / 结束帧",
        default=60,
    )
    seq_frames: bpy.props.IntProperty(
        name="Frame Count / 采样帧数",
        default=16,
        min=4,
        max=40,
    )
    seq_size: bpy.props.IntProperty(
        name="Sequence Size / 序列分辨率",
        default=512,
        min=256,
        max=1024,
    )
    seq_tilt_deg: bpy.props.FloatProperty(
        name="Tilt Angle / 倾斜角度 (°)",
        default=8.0,
        min=2.0,
        max=30.0,
    )
    seq_colour: bpy.props.BoolProperty(
        name="Sequence Colour / 彩色序列",
        default=False,
    )
    update_linked_item: bpy.props.BoolProperty(
        name="Update Existing Linked Item / 原位更新已联动对象",
        description="Reuse a stable sourceKey so repeated sends update the same Discratcher item instead of adding duplicates",
        default=True,
    )
    live_sync_enabled: bpy.props.BoolProperty(
        name="Live Workspace Sync / 工作区实时联动",
        description="Automatically push edits from this Blender workspace to Discratcher without stealing focus",
        default=False,
        update=lambda self, ctx: _on_live_sync_toggled(self, ctx),
    )
    live_sync_mode: bpy.props.EnumProperty(
        name="Live Mode / 实时模式",
        items=[
            ("MODEL", "3D Model (GLB)", "Push geometry, materials, and transforms live"),
            ("PICTURE", "Picture Render (PNG)", "Re-render transparent view live (supports viewport tracking)"),
            ("SEQUENCE", "Sequence Frames", "Re-render sequence frames live"),
        ],
        default="MODEL",
    )
    live_debounce_sec: bpy.props.FloatProperty(
        name="Debounce / 防抖延迟 (s)",
        description="Quiet period after edits before pushing a live update",
        default=0.6,
        min=0.2,
        max=5.0,
    )
    live_track_viewport: bpy.props.BoolProperty(
        name="Track 3D Viewport / 跟随视口旋转缩放在图",
        description="In Picture mode, also sync when orbiting or zooming the 3D Viewport",
        default=True,
    )
    live_status: bpy.props.StringProperty(
        name="Live Status / 实时状态",
        default="",
    )


# ---------------------------------------------------------------------------
# Shared Export / Live Sync Engine
# ---------------------------------------------------------------------------

def _source_key(kind, scope):
    return f"blender:live:{kind}:{scope}" if scope else f"blender:live:{kind}"


def _tag_redraw_view3d():
    try:
        wm = getattr(bpy.context, "window_manager", None)
        if wm is None:
            return
        for win in wm.windows:
            scr = getattr(win, "screen", None)
            if scr is None:
                continue
            for area in scr.areas:
                if area.type == "VIEW_3D":
                    area.tag_redraw()
    except Exception:
        pass


def _viewport_signature(context):
    try:
        wm = getattr(context, "window_manager", None)
        if wm is None:
            return None
        for win in wm.windows:
            scr = getattr(win, "screen", None)
            if scr is None:
                continue
            for area in scr.areas:
                if area.type != "VIEW_3D":
                    continue
                for space in area.spaces:
                    if space.type != "VIEW_3D":
                        continue
                    rv3d = getattr(space, "region_3d", None)
                    if rv3d is None:
                        continue
                    mat_sig = tuple(round(v, 3) for row in rv3d.view_matrix for v in row)
                    return (
                        mat_sig,
                        rv3d.view_perspective,
                        round(rv3d.view_distance, 3),
                        round(space.lens, 2),
                    )
    except Exception:
        pass
    return None


def _export_and_send(context, mode, *, live_update, focus_window, for_live_tick=False):
    global _IS_EXPORTING, _DIRTY_SINCE
    props = context.scene.discratcher_bridge
    targets = collect_target_meshes(context, props.target_scope)
    if mode == "MODEL" and not targets:
        raise RuntimeError("No mesh objects found")
    if mode in {"PICTURE", "SEQUENCE"} and not targets and props.camera_source == "AUTO_FRONT":
        raise RuntimeError("No mesh objects found for Auto Front")

    url = resolve_bridge_url(props)
    props.bridge_url = url
    base_name = _derive_base_name(context, targets)
    use_source_key = bool(live_update)

    _IS_EXPORTING = True
    tmp_prefix = f"discratcher_{mode.lower()}_"
    tmp_dir = tempfile.mkdtemp(prefix=tmp_prefix)
    try:
        if mode == "MODEL":
            glb_path = os.path.join(tmp_dir, f"{_safe_name(base_name)}.glb")
            f0 = (
                context.scene.frame_start
                if props.seq_use_scene_range
                else props.seq_frame_start
            )
            f1 = (
                context.scene.frame_end
                if props.seq_use_scene_range
                else props.seq_frame_end
            )
            motion = export_glb_non_destructive(
                context=context,
                targets=targets,
                glb_path=glb_path,
                orientation=props.orientation,
                fix_custom_shaders=props.fix_custom_shaders,
                bake_materials=False if for_live_tick else props.bake_materials,
                bake_size=props.bake_size,
                export_rigid_motion=props.export_rigid_motion,
                frame_start=f0,
                frame_end=f1,
            )
            payload = {
                "path": glb_path,
                "name": base_name,
                "colour": bool(props.model_colour),
                "mode": "transform" if motion is not None else "real",
                "tiltDeg": 8.0 if motion is not None else 0.0,
                "motion": motion,
                "liveUpdate": bool(live_update),
                "focusWindow": bool(focus_window),
            }
            if use_source_key:
                payload["sourceKey"] = _source_key("model", props.target_scope)
            _http_json(f"{url}/import/model", payload=payload, timeout=30.0)
            return f"model: {base_name}"

        if mode == "PICTURE":
            png_path = os.path.join(tmp_dir, f"{_safe_name(base_name)}.png")
            render_sz = min(int(props.render_size), 512) if for_live_tick else int(props.render_size)
            cam_src = (
                "VIEWPORT"
                if (for_live_tick and props.live_track_viewport and not bpy.app.background)
                else props.camera_source
            )
            render_transparent_frames(
                context=context,
                targets=targets,
                camera_source=cam_src,
                size=render_sz,
                out_paths=[png_path],
            )
            payload = {
                "path": png_path,
                "name": base_name,
                "colour": True,
                "liveUpdate": bool(live_update),
                "focusWindow": bool(focus_window),
            }
            if use_source_key:
                payload["sourceKey"] = _source_key("picture", "")
            _http_json(f"{url}/import/picture", payload=payload, timeout=30.0)
            return f"picture: {base_name}"

        scene = context.scene
        start = scene.frame_start if props.seq_use_scene_range else props.seq_frame_start
        end = scene.frame_end if props.seq_use_scene_range else props.seq_frame_end
        if end < start:
            start, end = end, start
        count = max(1, int(props.seq_frames))
        frame_nums = (
            [float(start)]
            if count == 1
            else [start + (end - start) * (i / (count - 1)) for i in range(count)]
        )
        seq_sz = min(int(props.seq_size), 512) if for_live_tick else int(props.seq_size)
        out_paths = [
            os.path.join(tmp_dir, f"frame_{i + 1:04d}.png") for i in range(count)
        ]
        render_transparent_frames(
            context=context,
            targets=targets,
            camera_source=props.camera_source,
            size=seq_sz,
            out_paths=out_paths,
            frame_numbers=frame_nums,
        )
        payload = {
            "frames": sorted(out_paths),
            "name": base_name,
            "colour": bool(props.seq_colour),
            "tiltDeg": float(props.seq_tilt_deg),
            "liveUpdate": bool(live_update),
            "focusWindow": bool(focus_window),
        }
        if use_source_key:
            payload["sourceKey"] = _source_key("sequence", props.target_scope)
        _http_json(f"{url}/import/sequence", payload=payload, timeout=60.0)
        return f"sequence ({count}f): {base_name}"
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)
        _DIRTY_SINCE = 0.0
        _IS_EXPORTING = False


def run_live_sync_once(context, mode_override=None, focus_window=False):
    """Run one live-workspace sync push to Discratcher safely (usable from timer or scripts)."""
    global _SYNC_COUNT
    props = context.scene.discratcher_bridge
    mode = mode_override or props.live_sync_mode
    try:
        summary = _export_and_send(
            context,
            mode,
            live_update=True,
            focus_window=focus_window,
            for_live_tick=True,
        )
        _SYNC_COUNT += 1
        stamp = time.strftime("%H:%M:%S")
        props.live_status = f"Live #{_SYNC_COUNT} · {stamp} ({summary})"
        _tag_redraw_view3d()
        return True
    except Exception as exc:
        props.live_status = f"Live error: {exc}"
        _tag_redraw_view3d()
        return False


def _ensure_live_timer():
    try:
        if not bpy.app.timers.is_registered(_live_sync_tick):
            bpy.app.timers.register(_live_sync_tick, first_interval=0.2)
    except Exception:
        pass


def _remove_live_timer():
    try:
        if bpy.app.timers.is_registered(_live_sync_tick):
            bpy.app.timers.unregister(_live_sync_tick)
    except Exception:
        pass


def _on_live_sync_toggled(props, context):
    global _DIRTY_SINCE, _LAST_VIEW_SIG, _LAST_FRAME
    if props.live_sync_enabled:
        _LAST_VIEW_SIG = _viewport_signature(context)
        _LAST_FRAME = context.scene.frame_current
        _DIRTY_SINCE = time.monotonic()
        props.live_status = "Live sync armed…"
        _ensure_live_timer()
    else:
        _DIRTY_SINCE = 0.0
        _LAST_VIEW_SIG = None
        props.live_status = "Live sync paused"
        _remove_live_timer()
    _tag_redraw_view3d()


@persistent
def _on_depsgraph_update(scene, depsgraph):
    global _DIRTY_SINCE
    if _IS_EXPORTING:
        return
    props = getattr(scene, "discratcher_bridge", None)
    if props is None or not props.live_sync_enabled:
        return
    for upd in getattr(depsgraph, "updates", ()):
        if isinstance(upd.id, _TRACKED_ID_TYPES):
            _DIRTY_SINCE = time.monotonic()
            return


@persistent
def _on_frame_change(scene, depsgraph=None):
    global _DIRTY_SINCE, _LAST_FRAME
    if _IS_EXPORTING:
        return
    props = getattr(scene, "discratcher_bridge", None)
    if props is None or not props.live_sync_enabled:
        return
    if props.live_sync_mode in {"MODEL", "PICTURE"} and scene.frame_current != _LAST_FRAME:
        _LAST_FRAME = scene.frame_current
        _DIRTY_SINCE = time.monotonic()


@persistent
def _on_load_pre(_dummy=None):
    global _DIRTY_SINCE, _LAST_VIEW_SIG, _LAST_FRAME
    _DIRTY_SINCE = 0.0
    _LAST_VIEW_SIG = None
    _LAST_FRAME = None
    _remove_live_timer()


def _live_sync_tick():
    global _DIRTY_SINCE, _LAST_VIEW_SIG
    ctx = bpy.context
    scene = getattr(ctx, "scene", None)
    props = getattr(scene, "discratcher_bridge", None) if scene is not None else None
    if props is None or not props.live_sync_enabled:
        return None
    if _IS_EXPORTING:
        return 0.2

    now = time.monotonic()
    if props.live_sync_mode == "PICTURE" and props.live_track_viewport and not bpy.app.background:
        sig = _viewport_signature(ctx)
        if sig is not None and sig != _LAST_VIEW_SIG:
            _LAST_VIEW_SIG = sig
            _DIRTY_SINCE = now

    if _DIRTY_SINCE > 0.0 and (now - _DIRTY_SINCE) >= float(props.live_debounce_sec):
        _DIRTY_SINCE = 0.0
        run_live_sync_once(ctx)
        return 0.2

    return 0.2


# ---------------------------------------------------------------------------
# Operators
# ---------------------------------------------------------------------------

class DISCRATCHER_OT_check_bridge(bpy.types.Operator):
    bl_idname = "discratcher.check_bridge"
    bl_label = "Check Bridge / 检测连接"
    bl_description = "Discover Discratcher bridge.json and check /health"

    def execute(self, context):
        props = context.scene.discratcher_bridge
        url = discover_bridge_url()
        props.bridge_url = url
        try:
            res = _http_json(f"{url}/health", payload=None, timeout=3.0)
            ver = res.get("version", "?")
            props.status_text = f"Connected v{ver} ({url})"
            self.report({"INFO"}, props.status_text)
            return {"FINISHED"}
        except Exception as exc:
            props.status_text = str(exc)
            self.report({"ERROR"}, props.status_text)
            return {"CANCELLED"}


class DISCRATCHER_OT_toggle_live_sync(bpy.types.Operator):
    bl_idname = "discratcher.toggle_live_sync"
    bl_label = "Toggle Live Sync / 切换实时联动"
    bl_description = "Start or stop real-time workspace sync with Discratcher"

    def execute(self, context):
        props = context.scene.discratcher_bridge
        props.live_sync_enabled = not props.live_sync_enabled
        return {"FINISHED"}


class DISCRATCHER_OT_send_model(bpy.types.Operator):
    bl_idname = "discratcher.send_model"
    bl_label = "Send 3D Model / 发送三维模型"
    bl_description = "Export target meshes as GLB (non-destructive) and send to Discratcher"

    def execute(self, context):
        props = context.scene.discratcher_bridge
        try:
            summary = _export_and_send(
                context,
                "MODEL",
                live_update=props.update_linked_item,
                focus_window=True,
                for_live_tick=False,
            )
            props.status_text = f"Sent {summary}"
            self.report({"INFO"}, props.status_text)
            return {"FINISHED"}
        except Exception as exc:
            props.status_text = f"Model export failed: {exc}"
            self.report({"ERROR"}, props.status_text)
            return {"CANCELLED"}


class DISCRATCHER_OT_send_picture(bpy.types.Operator):
    bl_idname = "discratcher.send_picture"
    bl_label = "Send Picture / 发送渲染图"
    bl_description = "Render transparent RGBA PNG and send to Discratcher"

    def execute(self, context):
        props = context.scene.discratcher_bridge
        try:
            summary = _export_and_send(
                context,
                "PICTURE",
                live_update=props.update_linked_item,
                focus_window=True,
                for_live_tick=False,
            )
            props.status_text = f"Sent {summary}"
            self.report({"INFO"}, props.status_text)
            return {"FINISHED"}
        except Exception as exc:
            props.status_text = f"Picture render failed: {exc}"
            self.report({"ERROR"}, props.status_text)
            return {"CANCELLED"}


class DISCRATCHER_OT_send_sequence(bpy.types.Operator):
    bl_idname = "discratcher.send_sequence"
    bl_label = "Send Sequence / 发送序列帧"
    bl_description = "Render evenly spaced transparent PNG frames and send sequence to Discratcher"

    def execute(self, context):
        props = context.scene.discratcher_bridge
        try:
            summary = _export_and_send(
                context,
                "SEQUENCE",
                live_update=props.update_linked_item,
                focus_window=True,
                for_live_tick=False,
            )
            props.status_text = f"Sent {summary}"
            self.report({"INFO"}, props.status_text)
            return {"FINISHED"}
        except Exception as exc:
            props.status_text = f"Sequence render failed: {exc}"
            self.report({"ERROR"}, props.status_text)
            return {"CANCELLED"}


# ---------------------------------------------------------------------------
# UI Panel
# ---------------------------------------------------------------------------

class DISCRATCHER_PT_main(bpy.types.Panel):
    bl_label = "Discratcher Bridge"
    bl_idname = "DISCRATCHER_PT_main"
    bl_space_type = "VIEW_3D"
    bl_region_type = "UI"
    bl_category = "Discratcher"

    def draw(self, context):
        layout = self.layout
        props = context.scene.discratcher_bridge
        if not (props.bridge_url or "").strip() or props.bridge_url.strip().rstrip("/") == DEFAULT_BRIDGE_URL:
            _schedule_url_sync()

        # Live Workspace Sync
        box = layout.box()
        box.label(text="Live Workspace Sync / 工作区实时联动", icon="RADIOBUT_ON" if props.live_sync_enabled else "RADIOBUT_OFF")
        row = box.row()
        row.operator(
            "discratcher.toggle_live_sync",
            text="Stop Live Sync / 停止实时联动" if props.live_sync_enabled else "Start Live Sync / 开启实时联动",
            icon="PAUSE" if props.live_sync_enabled else "PLAY",
            depress=props.live_sync_enabled,
        )
        box.prop(props, "live_sync_mode")
        box.prop(props, "live_debounce_sec")
        if props.live_sync_mode == "PICTURE":
            box.prop(props, "live_track_viewport")
        if props.live_status:
            box.label(text=props.live_status, icon="INFO")

        # Connection
        box = layout.box()
        box.label(text="Bridge / 桥接连接", icon="LINKED")
        box.prop(props, "bridge_url")
        box.prop(props, "update_linked_item")
        box.operator("discratcher.check_bridge", icon="FILE_REFRESH")
        if props.status_text:
            box.label(text=props.status_text, icon="INFO")

        # Scope & Orientation
        box = layout.box()
        box.label(text="Targets / 目标与朝向", icon="OBJECT_DATA")
        box.prop(props, "target_scope")
        box.prop(props, "orientation")

        # 3D Model
        box = layout.box()
        box.label(text="3D Model / 三维模型 (GLB)", icon="MESH_CUBE")
        box.prop(props, "fix_custom_shaders")
        box.prop(props, "bake_materials")
        if props.bake_materials:
            box.prop(props, "bake_size")
        box.prop(props, "model_colour")
        box.prop(props, "export_rigid_motion")
        box.operator("discratcher.send_model", icon="EXPORT")

        # Picture Render
        box = layout.box()
        box.label(text="Picture / 透明渲染图 (PNG)", icon="RENDER_STILL")
        box.prop(props, "camera_source")
        box.prop(props, "render_size")
        box.operator("discratcher.send_picture", icon="IMAGE_DATA")

        # Animation Sequence
        box = layout.box()
        box.label(text="Sequence / 序列帧动画", icon="RENDER_ANIMATION")
        box.prop(props, "seq_use_scene_range")
        if not props.seq_use_scene_range:
            row = box.row(align=True)
            row.prop(props, "seq_frame_start")
            row.prop(props, "seq_frame_end")
        box.prop(props, "seq_frames")
        box.prop(props, "seq_size")
        box.prop(props, "seq_tilt_deg")
        box.prop(props, "seq_colour")
        box.operator("discratcher.send_sequence", icon="SEQUENCE")


_CLASSES = (
    DiscratcherBridgeSettings,
    DISCRATCHER_OT_check_bridge,
    DISCRATCHER_OT_toggle_live_sync,
    DISCRATCHER_OT_send_model,
    DISCRATCHER_OT_send_picture,
    DISCRATCHER_OT_send_sequence,
    DISCRATCHER_PT_main,
)


def register():
    for cls in _CLASSES:
        bpy.utils.register_class(cls)
    bpy.types.Scene.discratcher_bridge = bpy.props.PointerProperty(
        type=DiscratcherBridgeSettings
    )
    if _on_depsgraph_update not in bpy.app.handlers.depsgraph_update_post:
        bpy.app.handlers.depsgraph_update_post.append(_on_depsgraph_update)
    if _on_frame_change not in bpy.app.handlers.frame_change_post:
        bpy.app.handlers.frame_change_post.append(_on_frame_change)
    if _on_load_pre not in bpy.app.handlers.load_pre:
        bpy.app.handlers.load_pre.append(_on_load_pre)
    _schedule_url_sync()


def unregister():
    _remove_live_timer()
    for handler_list, fn in (
        (bpy.app.handlers.depsgraph_update_post, _on_depsgraph_update),
        (bpy.app.handlers.frame_change_post, _on_frame_change),
        (bpy.app.handlers.load_pre, _on_load_pre),
    ):
        while fn in handler_list:
            handler_list.remove(fn)
    if hasattr(bpy.types.Scene, "discratcher_bridge"):
        del bpy.types.Scene.discratcher_bridge
    for cls in reversed(_CLASSES):
        bpy.utils.unregister_class(cls)


if __name__ == "__main__":
    register()
