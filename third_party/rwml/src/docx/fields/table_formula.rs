use super::apply_field_text_format;
use super::formula::{
    eval_formula_function, format_formula_general_number, format_formula_number,
    formula_instruction, formula_number_text, formula_truthy, FormulaNumberFormat, FormulaParser,
};

#[derive(Debug, Clone, Default)]
struct TableFormulaCell {
    text: String,
    contains_formula: bool,
    is_header_row: bool,
}

fn computed_table_formula_result(
    instruction: &str,
    rows: &[Vec<TableFormulaCell>],
    row: usize,
    col: usize,
) -> Option<String> {
    let spec = formula_instruction(instruction)?;
    if spec.expression.is_empty() || spec.expression.contains(['\\', '"']) {
        return None;
    }
    let expression = resolved_table_formula_expression(&spec.expression, rows, row, col)?;
    let mut parser = FormulaParser::new(&expression, None);
    let value = parser.parse()?;
    let text = match spec.number_format {
        Some(FormulaNumberFormat::Picture(format)) => format_formula_number(value, &format),
        Some(FormulaNumberFormat::General(format)) => format_formula_general_number(value, format),
        None => formula_number_text(value),
    }?;
    Some(apply_field_text_format(text, spec.text_format))
}

pub(crate) fn computed_span_free_table_formula_result(
    instruction: &str,
    rows: &[Vec<String>],
    row: usize,
    col: usize,
) -> Option<String> {
    let mut cells = rows
        .iter()
        .map(|table_row| {
            table_row
                .iter()
                .map(|text| TableFormulaCell {
                    text: text.clone(),
                    ..TableFormulaCell::default()
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    cells.get_mut(row)?.get_mut(col)?.contains_formula = true;
    computed_table_formula_result(instruction, &cells, row, col)
}

fn table_formula_row_is_header(row: &[TableFormulaCell]) -> bool {
    row.iter().any(|cell| cell.is_header_row)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableFormulaDirection {
    Left,
    Right,
    Above,
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableFormulaArgument {
    Direction(TableFormulaDirection),
    CurrentRow,
    CurrentColumn,
    Range {
        start_row: usize,
        start_col: usize,
        end_row: usize,
        end_col: usize,
    },
}

fn resolved_table_formula_expression(
    expression: &str,
    rows: &[Vec<TableFormulaCell>],
    row: usize,
    col: usize,
) -> Option<String> {
    let chars: Vec<_> = expression.chars().collect();
    let mut output = String::new();
    let mut pos = 0usize;
    let mut changed = false;
    while pos < chars.len() {
        if let Some((end, target_row, target_col)) = table_formula_cell_reference_at(&chars, pos) {
            let value = table_formula_direct_cell_value(rows, row, col, target_row, target_col)?;
            output.push_str(&formula_number_text(value)?);
            pos = end;
            changed = true;
            continue;
        }
        if chars[pos].is_ascii_alphabetic() {
            let start = pos;
            while pos < chars.len() && chars[pos].is_ascii_alphabetic() {
                pos += 1;
            }
            let name: String = chars[start..pos].iter().collect();
            let mut after_name = pos;
            while after_name < chars.len() && chars[after_name].is_whitespace() {
                after_name += 1;
            }
            if after_name < chars.len() && chars[after_name] == '(' {
                if let Some(close) = matching_formula_paren(&chars, after_name) {
                    let inner: String = chars[after_name + 1..close].iter().collect();
                    if name.eq_ignore_ascii_case("IF") {
                        if let Some(value) = computed_table_formula_if_value(&inner, rows, row, col)
                        {
                            output.push_str(&formula_number_text(value)?);
                            pos = close + 1;
                            changed = true;
                            continue;
                        }
                    }
                    if let Some(value) =
                        computed_table_formula_call_value(&name, &inner, rows, row, col)
                    {
                        output.push_str(&formula_number_text(value)?);
                        pos = close + 1;
                        changed = true;
                        continue;
                    }
                    if let Some(inner) = resolved_table_formula_expression(&inner, rows, row, col) {
                        output.push_str(&name);
                        output.push('(');
                        output.push_str(&inner);
                        output.push(')');
                        pos = close + 1;
                        changed = true;
                        continue;
                    }
                }
            }
            output.push_str(&name);
            continue;
        }
        output.push(chars[pos]);
        pos += 1;
    }
    changed.then_some(output)
}

fn computed_table_formula_if_value(
    expression: &str,
    rows: &[Vec<TableFormulaCell>],
    row: usize,
    col: usize,
) -> Option<f64> {
    let arguments = table_formula_top_level_argument_expressions(expression)?;
    if arguments.len() != 3 {
        return None;
    }
    let condition = table_formula_expression_value(arguments[0], rows, row, col)?;
    let selected = if formula_truthy(condition) {
        arguments[1]
    } else {
        arguments[2]
    };
    table_formula_expression_value(selected, rows, row, col)
}

fn table_formula_expression_value(
    expression: &str,
    rows: &[Vec<TableFormulaCell>],
    row: usize,
    col: usize,
) -> Option<f64> {
    let expression = resolved_table_formula_expression_or_original(expression, rows, row, col);
    let mut parser = FormulaParser::new(&expression, None);
    parser.parse()
}

fn resolved_table_formula_expression_or_original(
    expression: &str,
    rows: &[Vec<TableFormulaCell>],
    row: usize,
    col: usize,
) -> String {
    resolved_table_formula_expression(expression, rows, row, col)
        .unwrap_or_else(|| expression.trim().to_string())
}

fn table_formula_top_level_argument_expressions(expression: &str) -> Option<Vec<&str>> {
    let mut arguments = Vec::new();
    let mut separator = None;
    let mut depth = 0usize;
    let mut start = 0usize;
    for (index, ch) in expression.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' if depth == 0 => return None,
            ')' => depth = depth.checked_sub(1)?,
            ',' | ';' if depth == 0 => {
                if separator.replace(ch).is_some_and(|seen| seen != ch) {
                    return None;
                }
                let argument = expression[start..index].trim();
                if argument.is_empty() {
                    return None;
                }
                arguments.push(argument);
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    let argument = expression[start..].trim();
    if argument.is_empty() {
        return None;
    }
    arguments.push(argument);
    Some(arguments)
}

fn table_formula_cell_reference_at(chars: &[char], pos: usize) -> Option<(usize, usize, usize)> {
    if pos > 0 && chars.get(pos - 1) == Some(&':') {
        return None;
    }
    let mut end = pos;
    while chars
        .get(end)
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
    {
        end += 1;
    }
    if end == pos || chars.get(end) == Some(&':') {
        return None;
    }
    let mut after = end;
    while chars.get(after).is_some_and(|ch| ch.is_whitespace()) {
        after += 1;
    }
    if chars.get(after) == Some(&'(') {
        return None;
    }
    let token: String = chars[pos..end].iter().collect();
    let (row, col) = table_formula_cell_reference(&token)?;
    Some((end, row, col))
}

fn matching_formula_paren(chars: &[char], open: usize) -> Option<usize> {
    if chars.get(open) != Some(&'(') {
        return None;
    }
    let mut depth = 0usize;
    for (index, ch) in chars.iter().enumerate().skip(open + 1) {
        match ch {
            '(' => depth += 1,
            ')' if depth == 0 => return Some(index),
            ')' => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    None
}

fn computed_table_formula_call_value(
    function: &str,
    expression: &str,
    rows: &[Vec<TableFormulaCell>],
    row: usize,
    col: usize,
) -> Option<f64> {
    let values = table_formula_call_argument_values(expression, rows, row, col)?;
    if values.is_empty() {
        return None;
    }
    eval_formula_function(&function.to_ascii_uppercase(), &values)
}

fn table_formula_call_argument_values(
    expression: &str,
    rows: &[Vec<TableFormulaCell>],
    row: usize,
    col: usize,
) -> Option<Vec<f64>> {
    let mut values = Vec::new();
    let mut table_arguments = Vec::new();
    for raw_argument in table_formula_top_level_argument_expressions(expression)? {
        if let Some(argument) = table_formula_argument(raw_argument) {
            if table_arguments.contains(&argument) {
                return None;
            }
            table_arguments.push(argument);
            push_table_formula_argument_values(rows, row, col, argument, &mut values)?;
        } else {
            let value = table_formula_expression_value(raw_argument, rows, row, col)?;
            if !value.is_finite() {
                return None;
            }
            values.push(value);
        }
    }
    Some(values)
}

fn table_formula_argument(value: &str) -> Option<TableFormulaArgument> {
    if let Some(direction) = table_formula_direction(value) {
        return Some(TableFormulaArgument::Direction(direction));
    }
    if value.eq_ignore_ascii_case("R") {
        return Some(TableFormulaArgument::CurrentRow);
    }
    if value.eq_ignore_ascii_case("C") {
        return Some(TableFormulaArgument::CurrentColumn);
    }
    table_formula_range_reference(value)
}

fn table_formula_direction(value: &str) -> Option<TableFormulaDirection> {
    match value.to_ascii_uppercase().as_str() {
        "LEFT" => Some(TableFormulaDirection::Left),
        "RIGHT" => Some(TableFormulaDirection::Right),
        "ABOVE" => Some(TableFormulaDirection::Above),
        "BELOW" => Some(TableFormulaDirection::Below),
        _ => None,
    }
}

fn table_formula_range_reference(value: &str) -> Option<TableFormulaArgument> {
    let (start, end) = match value.split_once(':') {
        Some((start, end)) if !start.is_empty() && !end.is_empty() => (
            table_formula_cell_reference(start)?,
            table_formula_cell_reference(end)?,
        ),
        Some(_) => return None,
        None => {
            let cell = table_formula_cell_reference(value)?;
            (cell, cell)
        }
    };
    Some(TableFormulaArgument::Range {
        start_row: start.0.min(end.0),
        start_col: start.1.min(end.1),
        end_row: start.0.max(end.0),
        end_col: start.1.max(end.1),
    })
}

fn table_formula_cell_reference(value: &str) -> Option<(usize, usize)> {
    parse_rncn_cell_reference(value).or_else(|| parse_a1_cell_reference(value))
}

fn parse_rncn_cell_reference(value: &str) -> Option<(usize, usize)> {
    let value = value.trim();
    let rest = value
        .strip_prefix('R')
        .or_else(|| value.strip_prefix('r'))?;
    let c_index = rest.find(['C', 'c'])?;
    let (row, col_with_c) = rest.split_at(c_index);
    let col = &col_with_c[1..];
    if row.is_empty() || col.is_empty() {
        return None;
    }
    let row = row.parse::<usize>().ok()?.checked_sub(1)?;
    let col = col.parse::<usize>().ok()?.checked_sub(1)?;
    Some((row, col))
}

fn parse_a1_cell_reference(value: &str) -> Option<(usize, usize)> {
    let value = value.trim();
    let split = value.find(|ch: char| ch.is_ascii_digit())?;
    let (col, row) = value.split_at(split);
    if col.is_empty()
        || row.is_empty()
        || !col.chars().all(|ch| ch.is_ascii_alphabetic())
        || !row.chars().all(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    let mut col_index = 0usize;
    for ch in col.chars() {
        let digit = ch.to_ascii_uppercase() as u8 - b'A' + 1;
        col_index = col_index.checked_mul(26)?.checked_add(digit as usize)?;
    }
    let row_index = row.parse::<usize>().ok()?.checked_sub(1)?;
    Some((row_index, col_index.checked_sub(1)?))
}

fn push_table_formula_argument_values(
    rows: &[Vec<TableFormulaCell>],
    row: usize,
    col: usize,
    argument: TableFormulaArgument,
    values: &mut Vec<f64>,
) -> Option<()> {
    match argument {
        TableFormulaArgument::Direction(TableFormulaDirection::Left) => {
            for cell in rows.get(row)?.get(..col)? {
                push_table_formula_directional_cell_number(cell, values)?;
            }
        }
        TableFormulaArgument::Direction(TableFormulaDirection::Right) => {
            for cell in rows.get(row)?.get(col + 1..)? {
                push_table_formula_directional_cell_number(cell, values)?;
            }
        }
        TableFormulaArgument::Direction(TableFormulaDirection::Above) => {
            for table_row in rows.get(..row)? {
                if let Some(cell) = table_row.get(col) {
                    push_table_formula_directional_cell_number(cell, values)?;
                }
            }
        }
        TableFormulaArgument::Direction(TableFormulaDirection::Below) => {
            for table_row in rows.get(row + 1..)? {
                if table_formula_row_is_header(table_row) {
                    continue;
                }
                if table_row.iter().any(|cell| cell.contains_formula) {
                    break;
                }
                if let Some(cell) = table_row.get(col) {
                    push_table_formula_directional_cell_number(cell, values)?;
                }
            }
        }
        TableFormulaArgument::CurrentRow => {
            for (cell_index, cell) in rows.get(row)?.iter().enumerate() {
                if cell_index != col {
                    push_table_formula_directional_cell_number(cell, values)?;
                }
            }
        }
        TableFormulaArgument::CurrentColumn => {
            for (row_index, table_row) in rows.iter().enumerate() {
                if row_index != row {
                    if let Some(cell) = table_row.get(col) {
                        push_table_formula_directional_cell_number(cell, values)?;
                    }
                }
            }
        }
        TableFormulaArgument::Range {
            start_row,
            start_col,
            end_row,
            end_col,
        } => {
            for row_index in start_row..=end_row {
                let table_row = rows.get(row_index)?;
                for col_index in start_col..=end_col {
                    if row_index == row && col_index == col {
                        continue;
                    }
                    if let Some(cell) = table_row.get(col_index) {
                        push_table_formula_cell_number(cell, values)?;
                    }
                }
            }
        }
    }
    Some(())
}

fn push_table_formula_directional_cell_number(
    cell: &TableFormulaCell,
    values: &mut Vec<f64>,
) -> Option<()> {
    if cell.is_header_row {
        return Some(());
    }
    push_table_formula_cell_number(cell, values)
}

fn push_table_formula_cell_number(cell: &TableFormulaCell, values: &mut Vec<f64>) -> Option<()> {
    if cell.contains_formula {
        return None;
    }
    let text = cell.text.trim();
    if text.is_empty() {
        return None;
    }
    values.push(text.parse::<f64>().ok()?);
    Some(())
}

fn table_formula_direct_cell_value(
    rows: &[Vec<TableFormulaCell>],
    row: usize,
    col: usize,
    target_row: usize,
    target_col: usize,
) -> Option<f64> {
    if row == target_row && col == target_col {
        return None;
    }
    let cell = rows.get(target_row)?.get(target_col)?;
    if cell.contains_formula {
        return None;
    }
    let value = cell.text.trim().parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}
