#include "psy_v2.h"

/* Sample a pinned model using the static node index from models.mesh. */
int32_t inspect_grip(const uint32_t expected[8], uint32_t node, PsyBonePose *row) {
    for(uint32_t i=0;i<8;i++)row->mesh_id[i]=expected[i];
    return psy_v2_bone(psy_key("pilot"),psy_key("Visual"),psy_key("guide"),
                       node,(uintptr_t)row);
}
_Static_assert(PSY_BONE_READY == 1 && sizeof(PsyBonePose) == 176, "bone layout");

int32_t blend_joint(const uint32_t expected[8],uint32_t node) {
    const uint32_t entity=psy_key("pilot"),part=psy_key("Visual"),asset=psy_key("guide");
    PsyJointRead row={.version=PSY_JOINT_VERSION,.stage=PSY_JOINT_BASE};
    PsyJointWrite next={.version=PSY_JOINT_VERSION,.stage=PSY_AFTER_IK,.weights={0.5f,0,0}};
    for(uint32_t i=0;i<8;i++)row.mesh_id[i]=next.mesh_id[i]=expected[i];
    int32_t status=psy_v2_joint_read(entity,part,asset,node,(uintptr_t)&row);
    if(status!=PSY_BONE_READY)return status;
    for(uint32_t i=0;i<3;i++)next.translation[i]=row.translation[i];
    next.translation[1]+=.07f;
    return psy_v2_joint_write(entity,part,asset,node,(uintptr_t)&next);
}
_Static_assert(PSY_ANIMATION == 3 && sizeof(PsyJointRead) == 280 && sizeof(PsyJointWrite) == 92, "joint layout");
