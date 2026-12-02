//! Port of `@pixiv/three-vrm-node-constraint` (`VRMC_node_constraint`): roll, aim and
//! rotation constraints, updated in dependency order.

use crate::gltf::{f32_or, index};
use crate::scene::{NodeId, Scene};
use anyhow::{Result, bail};
use glam::{Quat, Vec3};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Roll { axis: Vec3, dst_rest: Quat, inv_dst_rest: Quat, inv_src_rest_mul_dst_rest: Quat },
    Aim { axis: Vec3, dst_rest: Quat },
    Rotation { dst_rest: Quat, inv_src_rest: Quat },
}

#[derive(Clone, Copy, Debug)]
pub struct Constraint {
    pub destination: NodeId,
    pub source: NodeId,
    pub weight: f32,
    pub kind: Kind,
}

fn from_unit_vectors(a: Vec3, b: Vec3) -> Quat {
    Quat::from_rotation_arc(a.normalize_or(Vec3::X), b.normalize_or(Vec3::X))
}

impl Constraint {
    fn dependencies(&self, scene: &Scene) -> Vec<NodeId> {
        let mut d = vec![self.source];
        if let (Kind::Aim { .. }, Some(p)) = (self.kind, scene.nodes[self.destination].parent) {
            d.push(p);
        }
        d
    }

    fn set_init_state(&mut self, scene: &Scene) {
        let dst = scene.nodes[self.destination].rotation;
        let src = scene.nodes[self.source].rotation;
        match &mut self.kind {
            Kind::Roll { dst_rest, inv_dst_rest, inv_src_rest_mul_dst_rest, .. } => {
                *dst_rest = dst;
                *inv_dst_rest = dst.inverse();
                *inv_src_rest_mul_dst_rest = src.inverse() * dst;
            }
            Kind::Aim { dst_rest, .. } => *dst_rest = dst,
            Kind::Rotation { dst_rest, inv_src_rest } => {
                *dst_rest = dst;
                *inv_src_rest = src.inverse();
            }
        }
    }

    fn update(&self, scene: &mut Scene) {
        let src = scene.nodes[self.source].rotation;
        let (rest, target) = match self.kind {
            Kind::Roll { axis, dst_rest, inv_dst_rest, inv_src_rest_mul_dst_rest } => {
                let delta = inv_dst_rest * src * inv_src_rest_mul_dst_rest;
                let n1 = delta * axis;
                (dst_rest, dst_rest * from_unit_vectors(n1, axis) * delta)
            }
            Kind::Aim { axis, dst_rest } => {
                scene.update_world_matrix(self.destination, true, false);
                scene.update_world_matrix(self.source, true, false);
                let parent = scene.parent_world_rotation(self.destination);
                let a0 = parent * (dst_rest * axis);
                let a1 = (scene.world_position(self.source) - scene.world_position(self.destination)).normalize_or_zero();
                (dst_rest, parent.inverse() * from_unit_vectors(a0, a1) * parent * dst_rest)
            }
            Kind::Rotation { dst_rest, inv_src_rest } => (dst_rest, dst_rest * (inv_src_rest * src)),
        };
        scene.nodes[self.destination].rotation = rest.slerp(target, self.weight);
    }
}

/// `VRMNodeConstraintManager`.
#[derive(Clone, Debug, Default)]
pub struct ConstraintManager {
    pub constraints: Vec<Constraint>,
}

impl ConstraintManager {
    fn order(&self, scene: &Scene) -> Result<Vec<usize>> {
        let mut order = Vec::new();
        let (mut tried, mut done) = (HashSet::new(), HashSet::new());
        for i in 0..self.constraints.len() {
            self.visit(i, scene, &mut tried, &mut done, &mut order)?;
        }
        Ok(order)
    }

    fn visit(&self, i: usize, scene: &Scene, tried: &mut HashSet<usize>, done: &mut HashSet<usize>, order: &mut Vec<usize>) -> Result<()> {
        if done.contains(&i) {
            return Ok(());
        }
        if !tried.insert(i) {
            bail!("VRMNodeConstraintManager: Circular dependency detected while updating constraints");
        }
        for dep in self.constraints[i].dependencies(scene) {
            for a in scene.ancestors_from_root(dep) {
                for k in (0..self.constraints.len()).filter(|&k| self.constraints[k].destination == a) {
                    self.visit(k, scene, tried, done, order)?;
                }
            }
        }
        order.push(i);
        done.insert(i);
        Ok(())
    }

    pub fn set_init_state(&mut self, scene: &Scene) -> Result<()> {
        for i in self.order(scene)? {
            self.constraints[i].set_init_state(scene);
        }
        Ok(())
    }

    pub fn update(&self, scene: &mut Scene) -> Result<()> {
        for i in self.order(scene)? {
            self.constraints[i].update(scene);
        }
        Ok(())
    }
}

/// `VRMNodeConstraintLoaderPlugin`. World matrices must be current.
pub fn load(json: &Value, scene: &Scene) -> Result<Option<ConstraintManager>> {
    let used = json["extensionsUsed"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some("VRMC_node_constraint")));
    if !used {
        return Ok(None);
    }
    let mut m = ConstraintManager::default();
    let n = json["nodes"].as_array().map_or(0, Vec::len);
    for (dst, node) in json["nodes"].as_array().into_iter().flatten().enumerate() {
        let ext = &node["extensions"]["VRMC_node_constraint"];
        if !ext.is_object() {
            continue;
        }
        if !matches!(ext["specVersion"].as_str(), Some("1.0" | "1.0-beta")) {
            log::warn!("VRMNodeConstraintLoaderPlugin: Unknown VRMC_node_constraint specVersion");
            continue;
        }
        let c = &ext["constraint"];
        let (def, kind) = if c["roll"].is_object() {
            let axis = match c["roll"]["rollAxis"].as_str() {
                Some("Y") => Vec3::Y,
                Some("Z") => Vec3::Z,
                _ => Vec3::X,
            };
            (
                &c["roll"],
                Kind::Roll { axis, dst_rest: Quat::IDENTITY, inv_dst_rest: Quat::IDENTITY, inv_src_rest_mul_dst_rest: Quat::IDENTITY },
            )
        } else if c["aim"].is_object() {
            let axis = match c["aim"]["aimAxis"].as_str() {
                Some("NegativeX") => Vec3::NEG_X,
                Some("PositiveY") => Vec3::Y,
                Some("NegativeY") => Vec3::NEG_Y,
                Some("PositiveZ") => Vec3::Z,
                Some("NegativeZ") => Vec3::NEG_Z,
                _ => Vec3::X,
            };
            (&c["aim"], Kind::Aim { axis, dst_rest: Quat::IDENTITY })
        } else if c["rotation"].is_object() {
            (&c["rotation"], Kind::Rotation { dst_rest: Quat::IDENTITY, inv_src_rest: Quat::IDENTITY })
        } else {
            continue;
        };
        let Some(source) = index(&def["source"]).filter(|s| *s < n) else { continue };
        m.constraints.push(Constraint { destination: dst, source, weight: f32_or(&def["weight"], 1.0), kind });
    }
    m.set_init_state(scene)?;
    Ok(Some(m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Node;

    #[test]
    fn rotation_and_roll_follow_source() {
        let mut scene = Scene::default();
        let src = scene.add(Node::new("src"), None);
        let dst = scene.add(Node::new("dst"), None);
        let mut m = ConstraintManager {
            constraints: vec![Constraint {
                destination: dst,
                source: src,
                weight: 0.5,
                kind: Kind::Rotation { dst_rest: Quat::IDENTITY, inv_src_rest: Quat::IDENTITY },
            }],
        };
        m.set_init_state(&scene).unwrap();
        scene.nodes[src].rotation = Quat::from_rotation_y(1.0);
        m.update(&mut scene).unwrap();
        assert!(scene.nodes[dst].rotation.angle_between(Quat::from_rotation_y(0.5)) < 1e-5);

        let roll =
            Kind::Roll { axis: Vec3::X, dst_rest: Quat::IDENTITY, inv_dst_rest: Quat::IDENTITY, inv_src_rest_mul_dst_rest: Quat::IDENTITY };
        let mut m = ConstraintManager { constraints: vec![Constraint { destination: dst, source: src, weight: 1.0, kind: roll }] };
        scene.nodes[src].rotation = Quat::IDENTITY;
        scene.nodes[dst].rotation = Quat::IDENTITY;
        m.set_init_state(&scene).unwrap();
        // Twist about X (0.7) plus a swing about Y: only the twist is transferred.
        scene.nodes[src].rotation = Quat::from_rotation_y(0.4) * Quat::from_rotation_x(0.7);
        m.update(&mut scene).unwrap();
        let r = scene.nodes[dst].rotation;
        assert!((r * Vec3::X).distance(Vec3::X) < 1e-5, "axis kept: {r}");
        assert!(r.angle_between(Quat::from_rotation_x(0.7)) < 1e-4, "twist: {r}");
    }
}
