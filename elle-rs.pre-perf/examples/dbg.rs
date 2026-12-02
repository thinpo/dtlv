fn main() {
    let src = std::env::args().nth(1).unwrap();
    match elle::parser::parse(&src) {
        Ok(exprs) => for e in exprs { println!("{:#?}", e); },
        Err(e) => println!("ERR {}", e),
    }
}
