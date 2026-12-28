use super::*;

/// A PDF of one page, 200 by 300 points, with a text field, a check box, two radio buttons and a list to choose from.
pub fn sample() -> Vec<u8> {
    let objects = [
        "<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[4 0 R 5 0 R 6 0 R 9 0 R]>>>>",
        "<</Type/Pages/Count 1/Kids[3 0 R]>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 300]/Annots[4 0 R 5 0 R 7 0 R 8 0 R 9 0 R]>>",
        "<</Type/Annot/Subtype/Widget/FT/Tx/T(name)/V(Ann)/MaxLen 20/Rect[10 250 110 270]>>",
        "<</Type/Annot/Subtype/Widget/FT/Btn/T(agree)/Rect[10 220 22 232]/AP<</N<</Yes 10 0 R/Off 10 0 R>>>>>>",
        "<</FT/Btn/Ff 32768/T(size)/V/S/Kids[7 0 R 8 0 R]>>",
        "<</Type/Annot/Subtype/Widget/Parent 6 0 R/Rect[10 190 22 202]/AP<</N<</S 10 0 R/Off 10 0 R>>>>>>",
        "<</Type/Annot/Subtype/Widget/Parent 6 0 R/Rect[40 190 52 202]/AP<</N<</L 10 0 R/Off 10 0 R>>>>>>",
        "<</Type/Annot/Subtype/Widget/FT/Ch/Ff 131072/T(colour)/Opt[[(r)(Red)](Blue)]/Rect[10 150 110 170]>>",
        "<</Type/XObject/Subtype/Form/BBox[0 0 1 1]/Length 0>>\nstream\n\nendstream",
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut at = Vec::new();
    for (number, object) in objects.iter().enumerate() {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", number + 1).into_bytes());
    }
    let table = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).into_bytes());
    for offset in at {
        out.extend(format!("{offset:010} 00000 n \n").into_bytes());
    }
    let size = objects.len() + 1;
    out.extend(
        format!("trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{table}\n%%EOF\n").into_bytes(),
    );
    out
}

fn held(form: &Form) -> Vec<&str> {
    form.values.values().map(String::as_str).collect()
}

#[test]
fn fields_are_read_where_they_are_and_what_is_filled_in_is_appended() {
    let bytes = sample();
    let form = read(&bytes).expect("read");
    assert_eq!(form.widgets.len(), 5);
    assert_eq!(held(&form), ["Ann", "Off", "S", ""]);
    // Measured from the top of the page.
    let name = &form.widgets[0];
    assert_eq!((name.page, name.area), (0, [10.0, 30.0, 100.0, 20.0]));
    assert_eq!(
        form.widgets[4].kind,
        Kind::Choice {
            options: vec![("r".into(), "Red".into()), ("Blue".into(), "Blue".into())]
        }
    );

    let mut values = form.values.clone();
    let fields: Vec<ObjectId> = values.keys().copied().collect();
    for (field, value) in fields.iter().zip(["Zoë 名前", "Yes", "L", "r"]) {
        values.insert(*field, value.to_owned());
    }
    let written = fill(&bytes, &form, &values).expect("filled");
    assert!(written.starts_with(&bytes), "what was there stays");
    let again = read(&written).expect("read again");
    assert_eq!(held(&again), ["Zoë 名前", "Yes", "L", "r"]);
}

#[test]
fn a_turned_page_and_what_is_not_a_pdf() {
    let seen = [0.0, 0.0, 200.0, 300.0];
    let rect = [10.0, 250.0, 110.0, 270.0];
    assert_eq!(shown(rect, seen, 90), [250.0, 10.0, 20.0, 100.0]);
    assert_eq!(shown(rect, seen, 180), [90.0, 250.0, 100.0, 20.0]);
    assert_eq!(shown(rect, seen, -90), [30.0, 90.0, 20.0, 100.0]);
    assert!(read(b"not a PDF").is_err());
}
