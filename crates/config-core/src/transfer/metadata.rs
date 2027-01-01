use super::{import::Target, package::{PortableConfig, TransferData}};
use crate::{model::*, state};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

// 包内标识只用于查引用，目标机通过产品和名称复用本地模板，避免外部 ID 接管已有记录。
struct TemplateMapping {
    id: String,
    source_revision: u64,
    revision: u64,
}

fn templates(
    next: &mut PanelState, incoming: &[Template], imported: &HashSet<&str>,
) -> Result<HashMap<String, TemplateMapping>> {
    let external: HashSet<_> = next.bindings.iter().filter(|b| !imported.contains(b.config_id.as_str()))
        .map(|b| b.template_id.as_str()).collect();
    let local: HashMap<_, _> = next.templates.iter().enumerate()
        .map(|(i, t)| ((t.kind, t.name.clone()), i)).collect();
    let mut mapped = HashMap::new();
    let mut order = Vec::new();
    for source in incoming {
        let target = if let Some(&index) = local.get(&(source.kind, source.name.clone())) {
            let current = &next.templates[index];
            if current.content != source.content {
                if external.contains(current.id.as_str()) {
                    return Err(format!("通用配置「{}」还绑定了迁移包以外的本机配置，请先处理同名冲突。", source.name));
                }
                next.templates[index] = Template {
                    content: source.content.clone(), revision: state::next_revision(current.revision)?, ..current.clone()
                };
            }
            &next.templates[index]
        } else {
            let template = Template { id: Uuid::new_v4().to_string(), ..source.clone() };
            next.templates.push(template);
            &next.templates[next.templates.len() - 1]
        };
        order.push(target.id.clone());
        mapped.insert(source.id.clone(), TemplateMapping {
            id: target.id.clone(), source_revision: source.revision, revision: target.revision,
        });
    }
    next.template_order = prepend(order, &next.template_order);
    Ok(mapped)
}

// 迁入条目保持包内顺序，原机独有条目按原有顺序排在其后。
fn prepend(mut incoming: Vec<String>, local: &[String]) -> Vec<String> {
    let ids: HashSet<_> = incoming.iter().collect();
    let remaining: Vec<_> = local.iter().filter(|id| !ids.contains(id)).cloned().collect();
    incoming.extend(remaining);
    incoming
}

fn groups(
    existing: &[ConfigGroup], incoming: &[ConfigGroup], by_filename: &HashMap<&str, &Target>,
    imported: &HashSet<&str>,
) -> Result<Vec<ConfigGroup>> {
    let indexes: HashMap<_, _> = existing.iter().enumerate()
        .map(|(i, group)| ((group.kind, group.name.as_str()), i)).collect();
    let mut remaining: Vec<_> = existing.iter().map(|group| Some(ConfigGroup {
        config_ids: group.config_ids.iter().filter(|id| !imported.contains(id.as_str())).cloned().collect(),
        ..group.clone()
    })).collect();
    let mut groups = Vec::new();
    for group in incoming {
        let old = indexes.get(&(group.kind, group.name.as_str())).and_then(|i| remaining[*i].take());
        let mut members = group.config_ids.iter().map(|filename| {
            by_filename.get(filename.as_str()).map(|t| t.id.clone())
                .ok_or_else(|| format!("分组「{}」的成员不存在：{filename}", group.name))
        }).collect::<Result<Vec<_>>>()?;
        let id = if let Some(old) = old {
            members.extend(old.config_ids);
            old.id
        } else { Uuid::new_v4().to_string() };
        groups.push(ConfigGroup { id, config_ids: members, name: group.name.clone(), kind: group.kind });
    }
    groups.extend(remaining.into_iter().flatten());
    Ok(groups)
}

fn binding(
    config: &PortableConfig, target: &Target, templates: &HashMap<String, TemplateMapping>,
) -> Result<Option<Binding>> {
    let Some(source) = &config.binding else { return Ok(None) };
    let template = templates.get(&source.template_id).ok_or("导入的绑定缺少通用配置。")?;
    // 只迁移引用，外部改动标记、上次应用的正文和用户的保护规则均来自原绑定。
    let revision = if source.applied_revision == template.source_revision {
        template.revision
    } else { source.applied_revision };
    Ok(Some(Binding {
        config_id: target.id.clone(), config_path: Some(target.path.clone()),
        template_id: template.id.clone(), merge_priority: source.merge_priority,
        applied_content: source.applied_content.clone(), applied_revision: revision,
        last_hash: source.last_hash.clone(), overrides: source.overrides.clone(),
        priority_overrides: source.priority_overrides.clone(),
    }))
}

pub(super) fn merge(
    plan: &mut ApplyPlan, data: &TransferData, targets: &[Target], inventory: &Inventory, preferences: PanelPreferences,
) -> Result<()> {
    let next = &mut plan.after_state;
    let imported: HashSet<_> = targets.iter().map(|target| target.id.as_str()).collect();
    let mapped = templates(next, &data.templates, &imported)?;
    let mut by_filename = HashMap::new();
    let mut bindings = HashMap::new();
    for (config, target) in data.configs.iter().zip(targets) {
        by_filename.insert(config.filename.as_str(), target);
        if let Some(binding) = binding(config, target, &mapped)? {
            bindings.insert(target.id.as_str(), binding);
        }
    }
    // 原位替换已有绑定，避免仅因数组顺序改变就产生一次新备份。
    let mut merged = Vec::new();
    for current in std::mem::take(&mut next.bindings) {
        if let Some(binding) = bindings.remove(current.config_id.as_str()) { merged.push(binding); }
        else if !imported.contains(current.config_id.as_str()) { merged.push(current); }
    }
    merged.extend(targets.iter().filter_map(|target| bindings.remove(target.id.as_str())));
    next.bindings = merged;
    // 仅当实际顺序变化才写入完整排序，原机直接导回自己的默认顺序不会生成备份。
    let defaults: Vec<_> = inventory.configs.iter().map(|entry| entry.id.clone()).collect();
    let local = prepend(next.config_order.clone(), &defaults);
    let order = prepend(targets.iter().map(|target| target.id.clone()).collect(), &local);
    if order != local { next.config_order = order; }
    next.config_groups = groups(&next.config_groups, &data.groups, &by_filename, &imported)?;
    if preferences != data.preferences {
        if next.preferences.is_none() { plan.initial_preferences = Some(preferences); }
        next.preferences = Some(data.preferences.clone());
    }
    plan.layout_snapshot = !state::same_layout(&plan.before_state, next)?;
    Ok(())
}
