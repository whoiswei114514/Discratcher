# SPDX-License-Identifier: GPL-3.0-or-later
# Standalone headless exporter invoked by Discratcher via:
# blender -b <file.blend> --python headless_export.py -- --kind model|picture|sequence --out <dir>
#   [--frames 16] [--size 512] [--colour 0|1] [--tilt 8.0] [--scope VISIBLE|SELECTED]

import argparse
import json
import math
import os
import re
import sys

import bpy
from mathutils import Vector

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


def collect_target_meshes(context, scope):
    scene = context.scene
    if scope == "SELECTED":
        objs = [o for o in context.selected_objects if o.type == "MESH"]
        if not objs:
            active = context.view_layer.objects.active
            if active is not None and active.type == "MESH":
                objs = [active]
        if not objs:
            objs = [o for o in context.visible_objects if o.type == "MESH"]
    else:
        objs = [o for o in context.visible_objects if o.type == "MESH"]
        if not objs:
            objs = [o for o in scene.objects if o.type == "MESH" and o.visible_get()]
        if not objs:
            objs = [o for o in context.selected_objects if o.type == "MESH"]
    if not objs:
        objs = [o for o in scene.objects if o.type == "MESH"]
    return objs


def compute_world_bounds(objects, depsgraph=None):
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
# Smart Shader Fixer & Cycles Baker (self-contained for standalone temp script)
# ---------------------------------------------------------------------------

def _is_standard_principled_material(mat):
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
    img = tex_node.image
    hay = " ".join(
        [
            img.name or "",
            os.path.basename(img.filepath or ""),
            tex_node.label or "",
            tex_node.name or "",
        ]
    ).lower()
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
    if node_tree is None or id(node_tree) in visited_trees:
        return []
    visited_trees.add(id(node_tree))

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
            score = _score_texture_candidate(node, node in color_fed_nodes)
            uv_name = _trace_uv_map_name(node, group_stack)
            results.append((score, node, uv_name))
        elif node.type == "GROUP" and node.node_tree is not None:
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


def _rebuild_principled_material(mat, image, uv_map_name=""):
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
    mesh = temp_obj.data
    if mesh.uv_layers:
        return mesh.uv_layers.active.name if mesh.uv_layers.active else mesh.uv_layers[0].name
    if not mesh.polygons:
        return ""
    uv_layer = mesh.uv_layers.new(name="UVMap")
    mesh.uv_layers.active = uv_layer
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


def _fix_temp_materials(context, temp_obj, mat_cache, created_mats, created_images):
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

        candidates = (
            _collect_texture_candidates(mat_copy.node_tree, set(), [])
            if (mat_copy.use_nodes and mat_copy.node_tree is not None)
            else []
        )
        candidates.sort(key=lambda item: item[0], reverse=True)
        best_tex = candidates[0][1] if candidates else None
        best_uv = candidates[0][2] if candidates else ""

        if best_tex is not None and best_tex.image is not None:
            _rebuild_principled_material(mat_copy, best_tex.image, best_uv or active_uv)
        elif mat_copy.use_nodes or mesh.color_attributes:
            baked_img = _bake_material_on_temp_obj(
                context, temp_obj, mat_copy, 1024, created_images
            )
            if baked_img is not None:
                uv_name = mesh.uv_layers.active.name if mesh.uv_layers.active else active_uv
                _rebuild_principled_material(mat_copy, baked_img, uv_name)


def export_model_glb(context, targets, glb_path):
    scene = context.scene
    prev_active = context.view_layer.objects.active
    prev_sel = list(context.selected_objects)

    temp_col = None
    temp_objs = []
    temp_meshes = []
    temp_mats = []
    created_images = []
    mat_cache = {}

    try:
        depsgraph = context.evaluated_depsgraph_get()
        temp_col = bpy.data.collections.new("__discratcher_headless_tmp")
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
            _fix_temp_materials(context, obj_copy, mat_cache, temp_mats, created_images)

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
            "export_yup": True,
            "export_materials": "EXPORT",
            "export_texcoords": True,
            "export_normals": True,
            "export_image_format": img_fmt,
            "export_draco_mesh_compression_enable": False,
            "export_animations": False,
        }
        kwargs = {k: v for k, v in raw_kwargs.items() if k in allowed}
        bpy.ops.export_scene.gltf(**kwargs)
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


# ---------------------------------------------------------------------------
# Auto-front camera & transparent PNG rendering
# ---------------------------------------------------------------------------

def _create_auto_front_camera(context, targets):
    depsgraph = context.evaluated_depsgraph_get()
    bb_min, bb_max = compute_world_bounds(targets, depsgraph=depsgraph)
    center = (bb_min + bb_max) * 0.5
    ext = bb_max - bb_min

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


def _render_with_fallback(scene):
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


def render_auto_front_frames(context, targets, size, out_paths, frame_numbers=None):
    scene = context.scene
    render = scene.render
    img_cfg = render.image_settings

    saved = {
        "camera": scene.camera,
        "res_x": render.resolution_x,
        "res_y": render.resolution_y,
        "res_pct": render.resolution_percentage,
        "file_format": img_cfg.file_format,
        "color_mode": img_cfg.color_mode,
        "film_transparent": render.film_transparent,
        "filepath": render.filepath,
        "frame_current": scene.frame_current,
        "frame_subframe": scene.frame_subframe,
        "engine": render.engine,
        "cycles_samples": scene.cycles.samples if hasattr(scene, "cycles") else None,
        "cycles_device": scene.cycles.device if hasattr(scene, "cycles") else None,
    }

    cam_obj = None
    cam_data = None
    temp_light_obj = None
    temp_light_data = None

    try:
        cam_obj, cam_data = _create_auto_front_camera(context, targets)
        scene.camera = cam_obj

        if not any(o.type == "LIGHT" for o in scene.objects):
            temp_light_data = bpy.data.lights.new(
                name="__discratcher_auto_sun", type="SUN"
            )
            temp_light_data.energy = 2.5
            temp_light_obj = bpy.data.objects.new(
                name="__discratcher_auto_sun", object_data=temp_light_data
            )
            scene.collection.objects.link(temp_light_obj)
            temp_light_obj.rotation_euler = (math.radians(45.0), 0.0, math.radians(-30.0))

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
        if temp_light_obj is not None:
            try:
                bpy.data.objects.remove(temp_light_obj, do_unlink=True)
            except Exception:
                pass
        if temp_light_data is not None:
            try:
                bpy.data.lights.remove(temp_light_data)
            except Exception:
                pass
        if cam_obj is not None:
            try:
                bpy.data.objects.remove(cam_obj, do_unlink=True)
            except Exception:
                pass
        if cam_data is not None:
            try:
                bpy.data.cameras.remove(cam_data)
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
# CLI entrypoint
# ---------------------------------------------------------------------------

def main():
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    parser = argparse.ArgumentParser(description="Discratcher headless Blender exporter")
    parser.add_argument("--kind", required=True, choices=["model", "picture", "sequence"])
    parser.add_argument("--out", required=True, help="Output directory")
    parser.add_argument("--frames", type=int, default=16)
    parser.add_argument("--size", type=int, default=512)
    parser.add_argument("--colour", type=int, default=None)
    parser.add_argument("--tilt", type=float, default=8.0)
    parser.add_argument("--scope", default="VISIBLE", choices=["VISIBLE", "SELECTED"])
    parser.add_argument("--name", default=None)
    args = parser.parse_args(argv)

    os.makedirs(args.out, exist_ok=True)
    context = bpy.context
    targets = collect_target_meshes(context, args.scope)
    if not targets:
        raise RuntimeError("No MESH objects found in Blender scene")

    base_name = args.name or _derive_base_name(context, targets)
    safe = _safe_name(base_name)

    if args.kind == "model":
        colour = bool(args.colour) if args.colour is not None else False
        glb_path = os.path.abspath(os.path.join(args.out, f"{safe}.glb"))
        export_model_glb(context, targets, glb_path)
        result = {
            "kind": "model",
            "path": glb_path,
            "frames": [],
            "name": base_name,
            "colour": colour,
            "tiltDeg": 0.0,
        }
    elif args.kind == "picture":
        colour = bool(args.colour) if args.colour is not None else True
        png_path = os.path.abspath(os.path.join(args.out, f"{safe}.png"))
        render_auto_front_frames(context, targets, args.size, [png_path])
        result = {
            "kind": "picture",
            "path": png_path,
            "frames": [],
            "name": base_name,
            "colour": colour,
            "tiltDeg": 0.0,
        }
    else:
        colour = bool(args.colour) if args.colour is not None else False
        count = max(1, min(40, int(args.frames)))
        scene = context.scene
        start = scene.frame_start
        end = scene.frame_end
        if end < start:
            start, end = end, start
        if count == 1:
            frame_nums = [float(start)]
        else:
            frame_nums = [
                start + (end - start) * (i / (count - 1)) for i in range(count)
            ]
        frame_paths = [
            os.path.abspath(os.path.join(args.out, f"frame_{i + 1:04d}.png"))
            for i in range(count)
        ]
        render_auto_front_frames(
            context, targets, args.size, frame_paths, frame_numbers=frame_nums
        )
        result = {
            "kind": "sequence",
            "path": frame_paths[0],
            "frames": frame_paths,
            "name": base_name,
            "colour": colour,
            "tiltDeg": float(args.tilt),
        }

    print("DISCRATCHER_RESULT_JSON:" + json.dumps(result, ensure_ascii=False), flush=True)


if __name__ == "__main__":
    main()
