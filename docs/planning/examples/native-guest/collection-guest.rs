{
    let mut out = kaji.collector(4)?;
    for (left, right) in [
        ("shows_usage_by_default", "reports_runtime_version"),
        ("missing_case", "rejects_extra_arguments"),
    ] {
        let results = kaji.join2(kaji.lookup(left), kaji.lookup(right)).await?;
        for result in results {
            match result {
                Ok(Some(hit)) => out.push(hit)?,
                Ok(None) => continue,
                Err(error) => return Err(error),
            }
        }
    }
    Ok(out)
}
