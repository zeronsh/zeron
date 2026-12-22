"""Repairs to the assembled editor, applied after every other step, in this order."""


def apply_all(root, patch):
    from . import copy_stays, designs_list, saving, walks, simulate
    for repair in (copy_stays, designs_list, saving, walks, simulate):
        repair.apply(root, patch)
