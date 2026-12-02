//! A tiny scene graph standing in for three.js' `Object3D` hierarchy.
//!
//! Nodes live in an arena and are addressed by [`NodeId`]. Each node has a local TRS and a
//! cached world matrix; like three.js, world matrices are only refreshed when asked
//! ([`Scene::update_world`] and friends), so code ported from three-vrm can keep its
//! explicit `updateWorldMatrix` calls in the same places.

use glam::{Mat4, Quat, Vec3};

pub type NodeId = usize;

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    /// Cached `parent.world * local`.
    pub world: Mat4,
    /// glTF mesh index drawn at this node.
    pub mesh: Option<usize>,
    /// glTF skin index used by the mesh at this node.
    pub skin: Option<usize>,
}

impl Node {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            parent: None,
            children: Vec::new(),
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            world: Mat4::IDENTITY,
            mesh: None,
            skin: None,
        }
    }

    #[must_use]
    pub fn local(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub nodes: Vec<Node>,
}

impl Scene {
    pub fn add(&mut self, mut node: Node, parent: Option<NodeId>) -> NodeId {
        let id = self.nodes.len();
        node.parent = parent;
        self.nodes.push(node);
        if let Some(p) = parent {
            self.nodes[p].children.push(id);
        }
        id
    }

    /// Re-parent `id` under `parent` (keeps the local transform, like `Object3D.add`).
    pub fn attach(&mut self, id: NodeId, parent: NodeId) {
        if let Some(old) = self.nodes[id].parent {
            self.nodes[old].children.retain(|c| *c != id);
        }
        self.nodes[id].parent = Some(parent);
        self.nodes[parent].children.push(id);
    }

    #[must_use]
    pub fn parent_world(&self, id: NodeId) -> Mat4 {
        self.nodes[id].parent.map_or(Mat4::IDENTITY, |p| self.nodes[p].world)
    }

    /// `updateWorldMatrix(updateParents, updateChildren)`.
    pub fn update_world_matrix(&mut self, id: NodeId, update_parents: bool, update_children: bool) {
        if update_parents && let Some(p) = self.nodes[id].parent {
            self.update_world_matrix(p, true, false);
        }
        self.nodes[id].world = self.parent_world(id) * self.nodes[id].local();
        if update_children {
            let mut stack: Vec<NodeId> = self.nodes[id].children.clone();
            while let Some(c) = stack.pop() {
                self.nodes[c].world = self.parent_world(c) * self.nodes[c].local();
                stack.extend(self.nodes[c].children.iter().copied());
            }
        }
    }

    /// Refresh every world matrix (`scene.updateMatrixWorld()`).
    pub fn update_world(&mut self) {
        let roots: Vec<NodeId> = (0..self.nodes.len()).filter(|&i| self.nodes[i].parent.is_none()).collect();
        for r in roots {
            self.update_world_matrix(r, false, true);
        }
    }

    #[must_use]
    pub fn world_position(&self, id: NodeId) -> Vec3 {
        self.nodes[id].world.w_axis.truncate()
    }

    /// World rotation, decomposed from the world matrix (`getWorldQuaternionLite`).
    #[must_use]
    pub fn world_rotation(&self, id: NodeId) -> Quat {
        self.nodes[id].world.to_scale_rotation_translation().1
    }

    #[must_use]
    pub fn parent_world_rotation(&self, id: NodeId) -> Quat {
        self.nodes[id].parent.map_or(Quat::IDENTITY, |p| self.world_rotation(p))
    }

    /// `id` and all of its descendants, depth first, parents before children.
    #[must_use]
    pub fn subtree(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            out.push(n);
            stack.extend(self.nodes[n].children.iter().rev().copied());
        }
        out
    }

    /// Ancestors of `id` from the root down to `id` itself (`traverseAncestorsFromRoot`).
    #[must_use]
    pub fn ancestors_from_root(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = vec![id];
        let mut cur = self.nodes[id].parent;
        while let Some(p) = cur {
            out.push(p);
            cur = self.nodes[p].parent;
        }
        out.reverse();
        out
    }

    /// Lowest common ancestor of a set of nodes (`lowestCommonAncestor`).
    #[must_use]
    pub fn lowest_common_ancestor(&self, nodes: &[NodeId]) -> Option<NodeId> {
        let mut counts = std::collections::HashMap::new();
        for &n in nodes {
            let mut cur = Some(n);
            while let Some(c) = cur {
                let v = counts.entry(c).or_insert(0usize);
                *v += 1;
                if *v == nodes.len() {
                    return Some(c);
                }
                cur = self.nodes[c].parent;
            }
        }
        None
    }

    #[must_use]
    pub fn find(&self, name: &str) -> Option<NodeId> {
        self.nodes.iter().position(|n| n.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_matrices_follow_the_hierarchy() {
        let mut s = Scene::default();
        let root = s.add(Node::new("root"), None);
        let mut child = Node::new("child");
        child.translation = Vec3::new(0.0, 1.0, 0.0);
        let c = s.add(child, Some(root));
        s.nodes[root].rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        s.update_world();
        assert!(s.world_position(c).abs_diff_eq(Vec3::new(-1.0, 0.0, 0.0), 1e-5));
        assert_eq!(s.ancestors_from_root(c), vec![root, c]);
        let d = s.add(Node::new("d"), Some(root));
        assert_eq!(s.lowest_common_ancestor(&[c, d]), Some(root));
    }
}
