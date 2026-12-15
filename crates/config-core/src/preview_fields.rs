use crate::{merge_policy::FieldValue, model::FieldLocations};

// 仅预览持有编辑基线和位置，保存、批量同步不额外解析原文。
#[derive(Default)]
pub(crate) struct PreviewFields<'a> {
    pub original: Option<&'a str>,
    pub locations: Option<FieldLocations>,
    pub overwritten_paths: Vec<Vec<String>>,
}

pub(crate) fn overwritten_paths<T: FieldValue>(original: &T, current: &T, after: &T) -> Vec<Vec<String>> {
    let mut paths = Vec::new();
    collect(Some(original), Some(current), Some(after), &mut Vec::new(), &mut paths);
    paths
}

fn collect<T: FieldValue>(
    original: Option<&T>, current: Option<&T>, after: Option<&T>,
    path: &mut Vec<String>, paths: &mut Vec<Vec<String>>,
) {
    let children = current.and_then(T::fields);
    let merged = after.and_then(T::fields);
    if children.is_none() && merged.is_none() {
        // 删除后被补回也属于编辑；两侧原本都缺少的通用新增项不提供操作。
        let same = |left: Option<&T>, right: Option<&T>| match (left, right) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => true,
            _ => false,
        };
        if !same(current, original) && !same(current, after) {
            paths.push(path.clone());
        }
        return;
    }
    // 叶子与对象互换时，单条规则无法安全覆盖整棵子树。
    if current.is_some() != children.is_some() || after.is_some() != merged.is_some() {
        return;
    }
    let local_keys = children.into_iter().flatten().map(|(key, _)| key);
    let added_keys = merged.into_iter().flatten().map(|(key, _)| key)
        .filter(|key| current.and_then(|value| value.child(key)).is_none());
    for key in local_keys.chain(added_keys) {
        path.push(key.to_owned());
        collect(
            original.and_then(|value| value.child(key)),
            current.and_then(|value| value.child(key)),
            after.and_then(|value| value.child(key)),
            path, paths,
        );
        path.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{merge_policy::rule, model::{Kind, MergePriority::*}, planner::merge_config};

    #[test]
    fn matching_local_values_resume_file_priority_only_at_their_own_paths() {
        let cases = [
            (Kind::Claude, r#"{"a.b":7,"a":{"b":1},"arr":[1,2],"same":null}"#,
             r#"{"a.b":8,"a":{"b":1},"arr":[ 1, 2 ],"same":null,"deleted":null}"#),
            (Kind::Codex, "'a.b'=7\na = {b=0x1}\narr = [1,\n2]\nsame='text'\n",
             "'a.b'=8\na.b=1\narr=[1,2]\nsame=\"text\"\ndeleted=1\n"),
        ];
        let rules = [rule(&["a.b"], Current), rule(&["a", "b"], Current), rule(&["arr"], Current),
            rule(&["same"], Template), rule(&["deleted"], Current)];
        for (kind, local, shared) in cases {
            for priority in [Template, Current] {
                let (after, _, active) = merge_config(kind, local, None, Some(shared), priority, &rules, None).unwrap();
                assert_eq!(active, [rules[0].clone(), rules[4].clone(), rules[3].clone()]);
                assert_eq!(after, local);
                // 重新引入被保留删除的字段后，JSON null 也能恢复跟随。
                let (_, _, restored) = merge_config(kind, shared, None, Some(shared), priority, &active, None).unwrap();
                assert_eq!(restored, [rules[3].clone()]);
                assert!(merge_config(kind, shared, None, Some(shared), priority, &[rule(&["a"], Current)], None).is_err());
            }
        }
    }

    #[test]
    fn only_edited_leaves_overwritten_by_the_merge_are_actionable() {
        let cases = [
            (Kind::Claude,
             r#"{"a.b":1,"a":{"b":1},"untouched":0,"same":1,"gone":null,"arr":[1]}"#,
             r#"{"a.b":2,"a":{"b":3},"untouched":0,"same":2,"arr":[2],"mine":true}"#,
             r#"{"a.b":4,"a":{"b":5},"untouched":1,"same":2,"gone":null,"arr":[3],"new":1}"#),
            (Kind::Codex,
             "'a.b'=1\na.b=1\nuntouched=0\nsame=1\ngone=0\narr=[1]\n",
             "'a.b'=2\na.b=3\nuntouched = 0 # 注释\nsame=2\narr=[\n 2,\n]\nmine=true\n",
             "'a.b'=4\na.b=5\nuntouched=1\nsame=2\ngone=0\narr=[3]\nnew=1\n"),
        ];
        for (kind, original, content, shared) in cases {
            let mut preview = PreviewFields { original: Some(original), ..Default::default() };
            merge_config(kind, content, None, Some(shared), Template, &[], Some(&mut preview)).unwrap();
            assert_eq!(preview.overwritten_paths, [vec!["a.b"], vec!["a", "b"], vec!["arr"], vec!["gone"]]);
            let keep = [rule(&["a", "b"], Current), rule(&["gone"], Current)];
            let (after, _, _) = merge_config(kind, content, None, Some(shared), Template, &keep, Some(&mut preview)).unwrap();
            assert_eq!(preview.overwritten_paths, [["a.b"], ["arr"]]);
            assert_eq!(merge_config(kind, content, None, Some(shared), Template, &keep, None).unwrap().0, after);
        }
    }

    #[test]
    fn equivalent_values_and_incompatible_parent_shapes_do_not_offer_a_rule() {
        let mut preview = PreviewFields { original: Some("x=1\narr=[1,2]\nname='a'\n"), ..Default::default() };
        let local = "x = 0x1\r\narr = [1, 2]\r\nname = \"a\" # 备注\r\n";
        merge_config(Kind::Codex, local, None, Some("x=2\narr=[]\nname='b'"), Template, &[], Some(&mut preview)).unwrap();
        assert!(preview.overwritten_paths.is_empty());
        preview.original = Some(r#"{"a":1,"b":{"k":1}}"#);
        let local = r#"{"a":2,"b":{"k":2}}"#;
        let shared = r#"{"a":{"k":3},"b":3}"#;
        merge_config(Kind::Claude, local, None, Some(shared), Template, &[], Some(&mut preview)).unwrap();
        assert!(preview.overwritten_paths.is_empty());
    }
}
