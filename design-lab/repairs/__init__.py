"""Repairs to the assembled editor, applied after every other step, in this order."""


def apply_all(root, patch):
    from . import copy_stays, designs_list
    for repair in (copy_stays, designs_list):
        repair.apply(root, patch)
