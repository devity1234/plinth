"""Fixed, offline geometry-only USDZ converter for owner-authorized scans."""
import bpy
import sys
from pathlib import Path

bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene
scene.unit_settings.system = 'METRIC'
scene.unit_settings.scale_length = 1
result = bpy.ops.wm.usd_import(
    filepath=str(Path(sys.argv[-1]).resolve()), scale=1,
    apply_unit_conversion_scale=True, import_materials=False,
    import_textures_mode='IMPORT_NONE', import_cameras=False, import_lights=False,
    import_curves=False, import_volumes=False, import_skeletons=False,
    import_blendshapes=False, set_frame_range=False)
if 'FINISHED' not in result or bpy.data.actions:
    raise ValueError("A static USD mesh is required")
graph = bpy.context.evaluated_depsgraph_get()
offset = 1
faces = 0
with open('converted.obj', 'x', encoding='ascii') as out:
    for instance in graph.object_instances:
        obj = instance.object
        if obj.type != 'MESH':
            continue
        if obj.animation_data or obj.data.animation_data or any(m.type == 'MESH_SEQUENCE_CACHE' for m in obj.modifiers):
            raise ValueError("Animated mesh")
        mat = instance.matrix_world.copy()
        mirror = mat.to_3x3().determinant() < 0
        mesh = obj.to_mesh()
        try:
            mesh.calc_loop_triangles()
            faces += len(mesh.loop_triangles)
            if offset + len(mesh.vertices) > 1000001 or faces > 1000000:
                raise ValueError('Mesh exceeds scan limits')
            for vertex in mesh.vertices:
                x, y, z = mat @ vertex.co
                out.write(f'v {x:.12g} {y:.12g} {z:.12g}\n')
            for tri in mesh.loop_triangles:
                a, b, c = (offset + i for i in tri.vertices)
                if mirror:
                    b, c = c, b
                out.write(f'f {a} {b} {c}\n')
            offset += len(mesh.vertices)
        finally:
            obj.to_mesh_clear()
if not faces:
    raise ValueError('Empty stage')
