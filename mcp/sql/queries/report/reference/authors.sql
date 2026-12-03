select a.rank, a.surname, a.givennames, count(*) over() as total_authors from pubauthor a join pub p on p.pub_id = a.pub_id where p.uniquename = $1 order by a.rank limit 1000
