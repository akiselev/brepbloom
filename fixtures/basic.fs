FeatureScript 2500;
import(path : "onshape/std/common.fs", version : "2500.0");

annotation { "Feature Type Name" : "Fixture" }
export const myFeature = defineFeature(function(context is Context, id is Id, definition is map)
    precondition {}
    {
        var sketch1 = newSketch(context, id + "Sketch1", {
            "sketchPlane" : qCreatedBy(makeId("Top.planeOp"), EntityType.FACE)
        });
        skLineSegment(sketch1, "L0", {"start" : vector(-10, -5) * millimeter, "end" : vector(10, -5) * millimeter});
        skLineSegment(sketch1, "L1", {"start" : vector(10, -5) * millimeter, "end" : vector(10, 5) * millimeter});
        skLineSegment(sketch1, "L2", {"start" : vector(10, 5) * millimeter, "end" : vector(-10, 5) * millimeter});
        skLineSegment(sketch1, "L3", {"start" : vector(-10, 5) * millimeter, "end" : vector(-10, -5) * millimeter});
        skSolve(sketch1);
        extrude(context, id + "Extrude1", {
            "entities" : qCreatedBy(id + "Sketch1", EntityType.FACE),
            "endBound" : BoundingType.BLIND,
            "depth" : 12 * millimeter,
            "operationType" : NewBodyOperationType.NEW
        });
    });
