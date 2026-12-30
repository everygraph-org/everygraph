// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Small tables of edges as programs save them: spreadsheets, R, pandas, Neo4j, Gephi, an accounting
//! system and banks, in the forms of several countries, and as SNAP and KONECT publish them, with the
//! graph that each one is. The names in them are of nobody.

/// A table as a program saves it, and its graph.
#[derive(Clone, Copy, Debug)]
pub struct Table {
    /// The program, its country and what is special in the table.
    pub name: &'static str,
    /// The bytes of the file.
    pub text: &'static [u8],
    /// The columns that the user asks for, as options of `everygraph ingest`.
    pub asked: &'static [&'static str],
    /// The options without which the table is refused, in the order in which a refusal names
    /// each; empty where it is read as it is.
    pub ways: &'static [&'static [&'static str]],
    /// Whether the graph is directed.
    pub directed: bool,
    /// The edges, in the order of the rows: source, target, and what they have of a weight and a
    /// time. A time that the file has as an integer is this integer.
    pub edges: &'static [(&'static str, &'static str, &'static str, &'static str)],
}

/// The tables.
pub const TABLES: &[Table] = &[
    Table {
        name: "Excel, United States, CSV UTF-8: a mark before the text, amounts in quotes, notes with line breaks",
        text: b"\xef\xbb\xbfPayer,Payee,Amount,Note\r\n\
            Ann Lee,Bob Ray,\"1,234.50\",\"first\nsecond, \"\"third\"\"\"\r\n\
            Bob Ray,Cy Poe,99,\r\n\
            Ann Lee,Cy Poe,\"12,000\",\"a\n\nb\"\r\n",
        asked: &["--weight", "Amount"],
        ways: &[],
        directed: true,
        edges: &[
            ("Ann Lee", "Bob Ray", "1234.5", ""),
            ("Bob Ray", "Cy Poe", "99", ""),
            ("Ann Lee", "Cy Poe", "12000", ""),
        ],
    },
    Table {
        name: "Excel, United States, CSV: the month first",
        text: b"From,To,Day\r\n101,102,1/5/2026\r\n102,103,1/15/2026\r\n",
        asked: &["--time", "Day"],
        ways: &[&["--time-format", "%m/%d/%Y"]],
        directed: true,
        edges: &[
            ("101", "102", "", "2026-01-05 00:00:00"),
            ("102", "103", "", "2026-01-15 00:00:00"),
        ],
    },
    Table {
        name: "Excel, Italy, CSV: semicolons, the day first, a total at the bottom",
        text: b"Ordinante;Beneficiario;Importo;Data\r\n\
            Anna;Bruno;1.234,50;05/01/2026\r\n\
            Bruno;Carla;12,00;15/01/2026\r\n\
            Carla;Anna;1.500;16/01/2026\r\n\
            Totale;;2.746,50;\r\n",
        asked: &["--weight", "Importo", "--time", "Data"],
        ways: &[&["--time-format", "%d/%m/%Y"], &["--skip-invalid"]],
        directed: false,
        edges: &[
            ("Anna", "Bruno", "1234.5", "2026-01-05 00:00:00"),
            ("Bruno", "Carla", "12", "2026-01-15 00:00:00"),
            ("Carla", "Anna", "1500", "2026-01-16 00:00:00"),
        ],
    },
    Table {
        name: "Excel, Italy, CSV: a title over two columns, and empty lines",
        text: b"Pagamenti di gennaio;;\r\n;;\r\nPagante;Ricevente;Importo\r\n\
            Anna;Bruno;12,50\r\nBruno;Carla;7,25\r\n",
        asked: &["--weight", "Importo"],
        ways: &[&["--skip-lines", "2"]],
        directed: false,
        edges: &[
            ("Anna", "Bruno", "12.5", ""),
            ("Bruno", "Carla", "7.25", ""),
        ],
    },
    Table {
        name: "Excel, Italy, CSV: a year above each column of figures",
        text: b"mittente;destinatario;2024;2025\r\n1;2;5;6\r\n2;3;1;2\r\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("1", "2", "", ""), ("2", "3", "", "")],
    },
    Table {
        name: "Excel, Italy, CSV: semicolons, and a comma in every name",
        text: b"Cognome, Nome;Cliente, Nome;Importo\r\n\
            Rossi, Anna;Bianchi, Bruno;100\r\nBianchi, Bruno;Verdi, Carla;200\r\n",
        asked: &[],
        ways: &[&["--separator", ";"]],
        directed: false,
        edges: &[
            ("Rossi, Anna", "Bianchi, Bruno", "", ""),
            ("Bianchi, Bruno", "Verdi, Carla", "", ""),
        ],
    },
    Table {
        name: "pandas, integers with a missing value in one column, which the other names as text",
        text: b"manager,person\n10.0,11\n11.0,12\n10.0,guest\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("10", "11", "", ""), ("11", "12", "", ""), ("10", "guest", "", "")],
    },
    Table {
        name: "Excel, Germany, CSV: its separator in the first line, a currency",
        text: "\u{feff}sep=;\r\nAuftraggeber;Empf\u{e4}nger;Betrag\r\n\
            M\u{fc}ller;Weiss;1.234,56 \u{20ac}\r\nWeiss;Kurz;-0,50 \u{20ac}\r\n"
            .as_bytes(),
        asked: &["--weight", "Betrag"],
        ways: &[],
        directed: false,
        edges: &[
            ("M\u{fc}ller", "Weiss", "1234.56", ""),
            ("Weiss", "Kurz", "-0.5", ""),
        ],
    },
    Table {
        name: "Excel, France, CSV: narrow blanks between the thousands",
        text: "\u{feff}Exp\u{e9}diteur;Destinataire;Montant\r\n\
            Zo\u{e9};L\u{e9}a;1\u{202f}234,50 \u{20ac}\r\nL\u{e9}a;Marc;12\u{202f}000,00 \u{20ac}\r\n"
            .as_bytes(),
        asked: &["--weight", "Montant"],
        ways: &[],
        directed: false,
        edges: &[
            ("Zo\u{e9}", "L\u{e9}a", "1234.5", ""),
            ("L\u{e9}a", "Marc", "12000", ""),
        ],
    },
    Table {
        name: "Excel, Italy, CSV: thousands alone, which decimals could be too",
        text: b"da;a;importo\r\n1;2;1.500\r\n2;3;2.750\r\n",
        asked: &["--weight", "importo"],
        ways: &[&["--decimal", ","]],
        directed: false,
        edges: &[("1", "2", "1500", ""), ("2", "3", "2750", "")],
    },
    Table {
        name: "LibreOffice, every text in quotes, a line break and a comma in a cell",
        text: b"\"Sender\",\"Receiver\",\"Amount\"\n\
            \"Ann, Ltd\",\"Bob\n(branch)\",1.5\n\"Bob\n(branch)\",\"Cy\",20\n",
        asked: &["--weight", "Amount"],
        ways: &[],
        directed: true,
        edges: &[
            ("Ann, Ltd", "Bob\n(branch)", "1.5", ""),
            ("Bob\n(branch)", "Cy", "20", ""),
        ],
    },
    Table {
        name: "LibreOffice, Italy, columns of integers that a program wrote as decimals",
        text: b"mittente;destinatario;ore\n1,0;2,0;1,5\n2,0;3,0;12,25\n",
        asked: &["--weight", "ore"],
        ways: &[],
        directed: false,
        edges: &[("1", "2", "1.5", ""), ("2", "3", "12.25", "")],
    },
    Table {
        name: "LibreOffice, a colon between the columns",
        text: b"anna:bruno:3\nbruno:carla:4\ncarla:dora:5\n",
        asked: &[],
        ways: &[&["--separator", ":"]],
        directed: false,
        edges: &[
            ("anna", "bruno", "", ""),
            ("bruno", "carla", "", ""),
            ("carla", "dora", "", ""),
        ],
    },
    Table {
        name: "Google Sheets, United States, CSV: no header",
        text: b"anna,bruno\r\nbruno,carla\r\ncarla,anna",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[
            ("anna", "bruno", "", ""),
            ("bruno", "carla", "", ""),
            ("carla", "anna", "", ""),
        ],
    },
    Table {
        name: "Google Sheets, Italy, CSV: commas between the columns and in the numbers",
        text: b"Da,A,Importo\r\nAnna,Bruno,\"1.234,50\"\r\nBruno,Carla,\"12,00\"\r\n",
        asked: &["--weight", "Importo"],
        ways: &[],
        directed: false,
        edges: &[
            ("Anna", "Bruno", "1234.5", ""),
            ("Bruno", "Carla", "12", ""),
        ],
    },
    Table {
        name: "Google Sheets, TSV: a column without a name, addresses",
        text: b"\tfrom\tto\tsent\r\n1\tann@example.org\tbob@example.org\t2026-01-05 10:30:00\r\n\
            2\tbob@example.org\tcy@example.org\t2026-01-06 08:00:00\r\n",
        asked: &["--time", "sent"],
        ways: &[],
        directed: true,
        edges: &[
            ("ann@example.org", "bob@example.org", "", "2026-01-05 10:30:00"),
            ("bob@example.org", "cy@example.org", "", "2026-01-06 08:00:00"),
        ],
    },
    Table {
        name: "Numbers, United States, CSV: the name of the table above it, dollars, the seller first",
        text: b"Table 1\r\nSeller,Buyer,Price\r\nAnn,Bob,\"$1,234.50\"\r\nBob,Cy,$2.00\r\n",
        asked: &["--weight", "Price"],
        ways: &[&["--skip-lines", "1"]],
        directed: true,
        edges: &[("Bob", "Ann", "1234.5", ""), ("Cy", "Bob", "2", "")],
    },
    Table {
        name: "Numbers, Switzerland, CSV: apostrophes, francs, points in the dates",
        text: "Von;Nach;Betrag;Datum\r\nBern;Chur;CHF 1\u{2019}234.50;31.12.2026\r\n\
            Chur;Genf;CHF 20.00;01.02.2027\r\n"
            .as_bytes(),
        asked: &["--weight", "Betrag", "--time", "Datum"],
        ways: &[&["--time-format", "%d.%m.%Y"]],
        directed: false,
        edges: &[
            ("Bern", "Chur", "1234.5", "2026-12-31 00:00:00"),
            ("Chur", "Genf", "20", "2027-02-01 00:00:00"),
        ],
    },
    Table {
        name: "SAP, Germany, list as text with tabs: the sign after the number, accounts with zeros",
        text: b"Absender\tEmpf.\tBetrag\r\n0000100012\t0000100013\t1.234,50-\r\n\
            0000100013\t0000100014\t20,00\r\n",
        asked: &["--source", "Absender", "--target", "Empf.", "--weight", "Betrag"],
        ways: &[],
        directed: false,
        edges: &[
            ("0000100012", "0000100013", "-1234.5", ""),
            ("0000100013", "0000100014", "20", ""),
        ],
    },
    Table {
        name: "SAP, list as text: rules and bars around the cells",
        text: b"Payments\r\n\r\n-------------------------\r\n|Payer |Payee |  Amount|\r\n\
            -------------------------\r\n|100012|100013|1,234.50|\r\n|100013|100014|   20.00|\r\n\
            -------------------------\r\n",
        asked: &["--weight", "Amount"],
        ways: &[&["--skip-lines", "3"], &["--skip-invalid"]],
        directed: true,
        edges: &[
            ("100012", "100013", "1234.5", ""),
            ("100013", "100014", "20", ""),
        ],
    },
    Table {
        name: "A bank, Germany: every cell in quotes, two digits of the year, columns by name",
        text: b"\"Auftragskonto\";\"Buchungstag\";\"Verwendungszweck\";\"Kontonummer/IBAN\";\"Betrag\"\r\n\
            \"DE001\";\"31.12.26\";\"Miete; Januar\";\"DE002\";\"-1.050,00\"\r\n\
            \"DE001\";\"02.01.27\";\"Strom\";\"DE003\";\"-45,10\"\r\n",
        asked: &[
            "--source",
            "Auftragskonto",
            "--target",
            "Kontonummer/IBAN",
            "--weight",
            "Betrag",
            "--time",
            "Buchungstag",
            "--directed",
        ],
        ways: &[&["--time-format", "%d.%m.%y"]],
        directed: true,
        edges: &[
            ("DE001", "DE002", "-1050", "2026-12-31 00:00:00"),
            ("DE001", "DE003", "-45.1", "2027-01-02 00:00:00"),
        ],
    },
    Table {
        name: "A bank, Italy: the account above the table, a day that could be a month",
        text: b"Conto;IT001\r\nPeriodo;gennaio\r\n\r\n\
            Data;Pagante;Beneficiario;Importo\r\n\
            05/01/2026;Anna;Bruno;1.250,00\r\n06/01/2026;Bruno;Carla;80,00\r\n",
        asked: &["--weight", "Importo", "--time", "Data"],
        ways: &[&["--skip-lines", "3"], &["--time-format", "%d/%m/%Y"]],
        directed: false,
        edges: &[
            ("Anna", "Bruno", "1250", "2026-01-05 00:00:00"),
            ("Bruno", "Carla", "80", "2026-01-06 00:00:00"),
        ],
    },
    Table {
        name: "A payment service, United Kingdom: the columns of a pair far apart, days of the year first",
        text: b"\"Date\",\"Name\",\"Gross\",\"From Email Address\",\"To Email Address\"\r\n\
            \"25/12/2026\",\"Bob\",\"-1,234.50\",\"ann@example.org\",\"bob@example.org\"\r\n\
            \"26/12/2026\",\"Ann\",\"3.00\",\"cy@example.org\",\"ann@example.org\"\r\n",
        asked: &["--weight", "Gross", "--time", "Date"],
        ways: &[&["--time-format", "%d/%m/%Y"]],
        directed: true,
        edges: &[
            ("ann@example.org", "bob@example.org", "-1234.5", "2026-12-25 00:00:00"),
            ("cy@example.org", "ann@example.org", "3", "2026-12-26 00:00:00"),
        ],
    },
    Table {
        name: "A pivot of a spreadsheet, Italy: a title over columns that are years",
        text: b"Vendite 2026;;;\r\nda;a;2025;2026\r\nAnna;Bruno;10;20\r\nBruno;Carla;3;4\r\n",
        asked: &["--weight", "4"],
        ways: &[&["--skip-lines", "1", "--header", "yes"]],
        directed: false,
        edges: &[("Anna", "Bruno", "20", ""), ("Bruno", "Carla", "4", "")],
    },
    Table {
        name: "A person: a title of more words than the rows have fields",
        text: b"Who met whom in 1932\n1 2\n2 3\n",
        asked: &[],
        ways: &[&["--skip-lines", "1"]],
        directed: false,
        edges: &[("1", "2", "", ""), ("2", "3", "", "")],
    },
    Table {
        name: "A program: a title over edges as NetworkX writes them",
        text: b"Who met whom, by year\n1 2 {'year': 1932, 'n': 3}\n2 3 {'year': 1933, 'n': 1}\n",
        asked: &[],
        ways: &[&["--skip-lines", "1", "--header", "no"]],
        directed: false,
        edges: &[("1", "2", "", ""), ("2", "3", "", "")],
    },
    Table {
        name: "A bank, Italy: a comma in the name of a column",
        text: b"IBAN payer;IBAN payee;amount, EUR\r\nIT001;IT002;1,50\r\nIT002;IT003;2,50\r\n",
        asked: &["--weight", "3"],
        ways: &[],
        directed: false,
        edges: &[("IT001", "IT002", "1.5", ""), ("IT002", "IT003", "2.5", "")],
    },
    Table {
        name: "R, write.table: the names of the columns, and rows that are numbered",
        text: b"\"who\" \"whom\"\n\"1\" \"Anna Rossi\" \"bruno\"\n\"2\" \"bruno\" \"carla\"\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("Anna Rossi", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "R, write.table: columns of integers without names of their own, and a weight",
        text: b"\"V1\" \"V2\" \"V3\"\n\"1\" 7 3 0.5\n\"2\" 3 5 1.25\n\"3\" 5 7 2\n",
        asked: &["--weight", "V3"],
        ways: &[],
        directed: false,
        edges: &[("7", "3", "0.5", ""), ("3", "5", "1.25", ""), ("5", "7", "2", "")],
    },
    Table {
        name: "R, write.table with tabs and without quotes",
        text: b"from\tto\n1\tAnna Rossi\tBianchi, B\n2\tBianchi, B\tcarla\n",
        asked: &[],
        ways: &[],
        directed: true,
        edges: &[("Anna Rossi", "Bianchi, B", "", ""), ("Bianchi, B", "carla", "", "")],
    },
    Table {
        name: "R, write.csv2 without the name of the first column",
        text: b"\"who\";\"whom\";\"w\"\n\"1\";\"anna\";\"bruno\";1,5\n\"2\";\"bruno\";\"carla\";2,25\n",
        asked: &["--weight", "w"],
        ways: &[],
        directed: false,
        edges: &[("anna", "bruno", "1.5", ""), ("bruno", "carla", "2.25", "")],
    },
    Table {
        name: "R, write.table: rows that have names",
        text: b"\"who\" \"whom\"\n\"Mazda RX4\" \"anna\" \"bruno\"\n\"Fiat 128\" \"bruno\" \"carla\"\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "R, write.table without quotes: a direction, and rows that have names",
        text: b"payer payee\nMazda anna bruno\nFiat bruno carla\n",
        asked: &[],
        ways: &[&["--skip-lines", "1", "--header", "no", "--source", "2", "--target", "3", "--directed"]],
        directed: true,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "Excel, CSV: a cell that is merged with the one before, as pandas names it",
        text: b"Name,Unnamed: 1,Amount\nanna,bruno,3\nbruno,carla,4\n",
        asked: &[],
        ways: &[&["--source", "1", "--target", "2"]],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "Excel, CSV: a count that nobody named, between the two ends",
        text: b"who,,whom\nanna,3,bruno\nbruno,4,carla\n",
        asked: &[],
        ways: &[&["--source", "1", "--target", "3"]],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "pandas, to_csv of a table that was sorted: its index out of order",
        text: b",who,whom\n12,anna,bruno\n7,bruno,carla\n3,carla,anna\n",
        asked: &[],
        ways: &[&["--source", "2", "--target", "3"]],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", ""), ("carla", "anna", "", "")],
    },
    Table {
        name: "pandas, a table of R with names of rows, read and written again",
        text: b"Unnamed: 0,gene_a,gene_b,score\nr1,P53,TP63,0.4\nr2,ACT,BRC,0.7\n",
        asked: &[],
        ways: &[&["--source", "2", "--target", "3"]],
        directed: false,
        edges: &[("P53", "TP63", "", ""), ("ACT", "BRC", "", "")],
    },
    Table {
        name: "A program: every text in quotes, and no name for the weight",
        text: b"\"from\",\"to\"\n\"anna\",\"bruno\",5\n\"bruno\",\"carla\",6\n",
        asked: &[],
        ways: &[&["--skip-lines", "1", "--header", "no", "--source", "1", "--target", "2", "--directed"]],
        directed: true,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "pandas, to_string: names, their index before them",
        text: b"     who   whom\n0   anna  bruno\n1  bruno  carla\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "pandas, to_string: integers, their index before them",
        text: b"   who  whom\n0    5     2\n1    2     3\n2    3     5\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("5", "2", "", ""), ("2", "3", "", ""), ("3", "5", "", "")],
    },
    Table {
        name: "pandas, to_string: columns that have numbers for names",
        text: b"       0      1\n0   anna  bruno\n1  bruno  carla\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "pandas, a table written, read and written again: its index twice",
        text: b"Unnamed: 0.1,Unnamed: 0,who,whom\n0,0,anna,bruno\n1,1,bruno,carla\n",
        asked: &[],
        ways: &[&["--source", "3", "--target", "4"]],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "pandas, to_csv(): codes of diseases, which have a point, after the index",
        text: b",icd_a,icd_b,patients,year\n0,250.00,401.9,12,2010\n1,401.9,272.4,7,2011\n",
        asked: &[],
        ways: &[&["--source", "icd_a", "--target", "icd_b"]],
        directed: false,
        edges: &[("250.00", "401.9", "", ""), ("401.9", "272.4", "", "")],
    },
    Table {
        name: "an export of ratings, with the score between the user and the item",
        text: b"user,score,item\n5,0.5,a\n6,0.7,b\n",
        asked: &[],
        ways: &[&["--source", "user", "--target", "item"]],
        directed: false,
        edges: &[("5", "a", "", ""), ("6", "b", "", "")],
    },
    Table {
        name: "a log, with the day first",
        text: b"day;who;whom\n2026-01-05;anna;bruno\n2026-01-06;bruno;carla\n",
        asked: &[],
        ways: &[&["--source", "who", "--target", "whom"]],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "a table of a database, with its key first",
        text: b"id,user_id,friend_id\n1,5,7\n2,5,8\n",
        asked: &[],
        ways: &[&["--source", "user_id", "--target", "friend_id"]],
        directed: false,
        edges: &[("5", "7", "", ""), ("5", "8", "", "")],
    },
    Table {
        name: "pandas, a sheet with a blank cell over the nodes, some rows kept and written again",
        text: b",Unnamed: 0,friend\n3,anna,bruno\n7,bruno,carla\n",
        asked: &[],
        ways: &[&["--source", "2", "--target", "3"]],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "Excel, CSV: two cells that are merged with the one before, as pandas names them",
        text: b"Name,Unnamed: 1,Unnamed: 2,Amount\nanna,3,bruno,0.5\nbruno,4,carla,0.7\n",
        asked: &[],
        ways: &[&["--source", "1", "--target", "3"]],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "Excel, CSV: a cell that is merged with the one before, over codes that have a point, as pandas names it",
        text: b"Diagnoses,Unnamed: 1,patients\n250.00,401.9,12\n401.9,272.4,7\n",
        asked: &[],
        ways: &[&["--source", "1", "--target", "2"]],
        directed: false,
        edges: &[("250.00", "401.9", "", ""), ("401.9", "272.4", "", "")],
    },
    Table {
        name: "Excel, CSV: a blank cell over codes that have a point",
        text: b"Diagnoses,,patients\n250.00,401.9,12\n401.9,272.4,7\n",
        asked: &[],
        ways: &[&["--source", "1", "--target", "2"]],
        directed: false,
        edges: &[("250.00", "401.9", "", ""), ("401.9", "272.4", "", "")],
    },
    Table {
        name: "Excel, CSV: a cell that is merged with the one before, over the numbers of sections",
        text: b"Section,Unnamed: 1,Pages\n1.2,3.4,17\n1.3,3.4,18\n",
        asked: &[],
        ways: &[&["--source", "1", "--target", "2"]],
        directed: false,
        edges: &[("1.2", "3.4", "", ""), ("1.3", "3.4", "", "")],
    },
    Table {
        name: "A sheet: a blank cell over the first column, of codes that have a point",
        text: b",icd_b,patients\n250.00,401.9,12\n401.9,272.4,7\n",
        asked: &[],
        ways: &[&["--source", "1", "--target", "2"]],
        directed: false,
        edges: &[("250.00", "401.9", "", ""), ("401.9", "272.4", "", "")],
    },
    Table {
        name: "pandas, a sheet with a blank cell over codes that have a point, written with its index",
        text: b",Unnamed: 0,icd_b,patients\n0,250.00,401.9,12\n1,401.9,272.4,7\n",
        asked: &[],
        ways: &[&["--source", "2", "--target", "3"]],
        directed: false,
        edges: &[("250.00", "401.9", "", ""), ("401.9", "272.4", "", "")],
    },
    Table {
        name: "pandas, a sheet with a blank cell over codes, some rows kept and written again",
        text: b"Unnamed: 0,Unnamed: 1,patients,ward\n3,250.00,401.9,a\n7,401.9,272.4,b\n",
        asked: &[],
        ways: &[&["--source", "2", "--target", "3"]],
        directed: false,
        edges: &[("250.00", "401.9", "", ""), ("401.9", "272.4", "", "")],
    },
    Table {
        name: "pandas, a sheet of two columns of codes, the first under a blank cell",
        text: b"Unnamed: 0,icd_b\n250.00,401.9\n401.9,272.4\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("250.00", "401.9", "", ""), ("401.9", "272.4", "", "")],
    },
    Table {
        name: "pandas, to_csv of a table with a time for each row",
        text: b",who,whom\n2026-01-05,anna,bruno\n2026-01-06,bruno,carla\n",
        asked: &[],
        ways: &[&["--source", "2", "--target", "3"]],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "pandas, to_csv of a table with a time for each row, and names that say a direction",
        text: b",source,target,amount\n2026-01-05,anna,bruno,0.5\n2026-01-06,bruno,carla,1.5\n",
        asked: &[],
        ways: &[],
        directed: true,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "pandas, to_csv of a table that was sorted, and names that say a direction",
        text: b",payer,payee,amount\n12,anna,bruno,0.5\n7,bruno,carla,1.5\n3,carla,anna,2.5\n",
        asked: &[],
        ways: &[],
        directed: true,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", ""), ("carla", "anna", "", "")],
    },
    Table {
        name: "A program: a mark at the end of every row, and none at the end of the names",
        text: b"a,b\n7,2,\n2,3,\n3,7,\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("7", "2", "", ""), ("2", "3", "", ""), ("3", "7", "", "")],
    },
    Table {
        name: "pandas, to_csv(): the index before a pair of names",
        text: b",source,target,weight\n0,anna,bruno,1.5\n1,bruno,carla,2.0\n",
        asked: &["--weight", "weight"],
        ways: &[],
        directed: true,
        edges: &[("anna", "bruno", "1.5", ""), ("bruno", "carla", "2", "")],
    },
    Table {
        name: "MovieLens, ratings.csv: a user, a film, a score and a time",
        text: b"userId,movieId,rating,timestamp\n1,31,2.5,1260759144\n2,1029,3.0,1260759179\n",
        asked: &["--weight", "rating", "--time", "timestamp"],
        ways: &[],
        directed: false,
        edges: &[("1", "31", "2.5", "1260759144"), ("2", "1029", "3", "1260759179")],
    },
    Table {
        name: "R, write.csv: the numbers of the rows, whose column has an empty name in quotes",
        text: b"\"\",\"from\",\"to\",\"weight\"\n\"1\",\"anna\",\"bruno\",1.5\n\"2\",\"bruno\",\"carla\",2\n",
        asked: &["--weight", "weight"],
        ways: &[],
        directed: true,
        edges: &[("anna", "bruno", "1.5", ""), ("bruno", "carla", "2", "")],
    },
    Table {
        name: "R, write.csv of columns without names of their own",
        text: b"\"\",\"V1\",\"V2\"\n\"1\",7,3\n\"2\",3,5\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("7", "3", "", ""), ("3", "5", "", "")],
    },
    Table {
        name: "SNAP, a directed graph: the names of the columns in a comment, tabs",
        text: b"# Directed graph (each unordered pair of nodes is saved once): web.txt \n# Nodes: 3 Edges: 2\n# FromNodeId\tToNodeId\n0\t1\n0\t2\n",
        asked: &[],
        ways: &[],
        directed: true,
        edges: &[("0", "1", "", ""), ("0", "2", "", "")],
    },
    Table {
        name: "SNAP, an undirected graph",
        text: b"# Undirected graph: ../../data/output/dblp.ungraph.txt\n# DBLP\n# Nodes: 3 Edges: 2\n# FromNodeId\tToNodeId\n0\t1\n0\t2\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("0", "1", "", ""), ("0", "2", "", "")],
    },
    Table {
        name: "SNAP, a network with times: blanks and no header",
        text: b"1 2 1082040961\n3 4 1082155839\n",
        asked: &["--time", "3"],
        ways: &[],
        directed: false,
        edges: &[("1", "2", "", "1082040961"), ("3", "4", "", "1082155839")],
    },
    Table {
        name: "SNAP, a network of trust: a score and a time with a fraction, no header",
        text: b"6,2,4,1289241911.72836\n6,5,-2,1289241941.53378\n",
        asked: &["--weight", "3"],
        ways: &[],
        directed: false,
        edges: &[("6", "2", "4", ""), ("6", "5", "-2", "")],
    },
    Table {
        name: "KONECT, a directed graph: a blank at the end of each row",
        text: b"% asym unweighted\n% 2 3 3\n1 2 \n2 3 \n",
        asked: &[],
        ways: &[],
        directed: true,
        edges: &[("1", "2", "", ""), ("2", "3", "", "")],
    },
    Table {
        name: "KONECT, an undirected graph with weights and times",
        text: b"% sym weighted\n1 2 3 1217567877\n2 3 1 1217567878\n",
        asked: &["--weight", "3", "--time", "4"],
        ways: &[],
        directed: false,
        edges: &[("1", "2", "3", "1217567877"), ("2", "3", "1", "1217567878")],
    },
    Table {
        name: "Neo4j, neo4j-admin: a property between the ends",
        text: b":START_ID,since:int,:END_ID,:TYPE\n1,2001,2,KNOWS\n2,2002,3,KNOWS\n",
        asked: &[],
        ways: &[],
        directed: true,
        edges: &[("1", "2", "", ""), ("2", "3", "", "")],
    },
    Table {
        name: "Neo4j, a query saved from its browser: every name with its variable",
        text: b"\"a.name\",\"b.name\"\n\"anna\",\"bruno\"\n\"bruno\",\"carla\"\n",
        asked: &[],
        ways: &[],
        directed: false,
        edges: &[("anna", "bruno", "", ""), ("bruno", "carla", "", "")],
    },
    Table {
        name: "Gephi, the table of the edges: a type, a number and a label for each edge",
        text: b"Source,Target,Type,Id,Label,Weight\n1,2,Directed,0,,1.0\n2,3,Directed,1,,2.5\n",
        asked: &["--weight", "Weight"],
        ways: &[],
        directed: true,
        edges: &[("1", "2", "1", ""), ("2", "3", "2.5", "")],
    },
];
